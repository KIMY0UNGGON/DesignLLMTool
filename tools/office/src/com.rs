//! Late-bound, apartment-local Automation. The caller closes its own documents and
//! application. Releasing an IDispatch reference alone does not perform Quit.

mod hangul;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{fmt, mem::ManuallyDrop, rc::Rc};
use windows::{
    core::{IUnknown, Interface, GUID, HSTRING, PCWSTR},
    Win32::{
        Foundation::{DISP_E_BADPARAMCOUNT, DISP_E_MEMBERNOTFOUND, DISP_E_PARAMNOTFOUND},
        System::{Com::*, Ole::*, Variant::*},
    },
};

#[derive(Debug)]
struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: one successful CoInitializeEx per guard, !Send via Rc.
        unsafe { CoUninitialize() }
    }
}

/// Dispatch and variant fields drop before their apartment guard.
#[derive(Clone, Debug)]
pub struct Com(IDispatch, Rc<Apartment>);

/// windows-rs owns the VARIANT, including its BSTRs, interfaces and SAFEARRAYs.
#[derive(Clone)]
pub struct V(VARIANT, Option<Rc<Apartment>>);

impl fmt::Debug for V {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("V")
            .field(&self.0.vt())
            .field(&self.json())
            .finish()
    }
}

impl Com {
    pub fn create(progid: &str) -> Result<Self> {
        ensure!(!progid.contains('\0'), "invalid ProgID");
        // SAFETY: the guard is installed immediately, including on a failed activation.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let apartment = Rc::new(Apartment);
            let id = CLSIDFromProgID(&HSTRING::from(progid))
                .with_context(|| format!("resolve {progid}"))?;
            let dispatch = CoCreateInstance(&id, None, CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER)
                .with_context(|| format!("create {progid}"))?;
            Ok(Self(dispatch, apartment))
        }
    }

    pub fn get(&self, name: &str) -> Result<V> {
        self.invoke(name, DISPATCH_PROPERTYGET, &[], &[], None)
    }

    pub fn obj(&self, name: &str) -> Result<Com> {
        self.get(name)?
            .object()
            .with_context(|| format!("{name} is not an object"))
    }

    pub fn set(&self, name: &str, value: impl Into<V>) -> Result<()> {
        self.set_at(name, &[], value)
    }

    pub fn set_at(&self, name: &str, indices: &[V], value: impl Into<V>) -> Result<()> {
        self.invoke(name, DISPATCH_PROPERTYPUT, indices, &[], Some(value.into()))?;
        Ok(())
    }

    pub fn call(&self, name: &str, args: &[V]) -> Result<V> {
        self.call_named(name, args, &[])
    }

    pub fn call_named(&self, name: &str, args: &[V], named: &[(&str, V)]) -> Result<V> {
        self.invoke(name, DISPATCH_METHOD, args, named, None)
    }

    /// Some Office collections implement indexing only on the returned object's default member.
    pub fn at(&self, name: &str, args: &[V]) -> Result<V> {
        let result = self.invoke(
            name,
            DISPATCH_PROPERTYGET | DISPATCH_METHOD,
            args,
            &[],
            None,
        );
        if !name.is_empty()
            && !args.is_empty()
            && result.as_ref().is_err_and(|e| {
                e.downcast_ref::<windows::core::Error>().is_some_and(|e| {
                    matches!(e.code(), DISP_E_BADPARAMCOUNT | DISP_E_MEMBERNOTFOUND)
                })
            })
        {
            return self
                .obj(name)?
                .item(args)
                .with_context(|| format!("index {name}"));
        }
        result
    }

    pub fn item(&self, args: &[V]) -> Result<V> {
        self.at("", args)
    }

    fn invoke(
        &self,
        name: &str,
        flags: DISPATCH_FLAGS,
        args: &[V],
        named: &[(&str, V)],
        put: Option<V>,
    ) -> Result<V> {
        self.invoke_raw(name, flags, args, named, put.as_ref(), true)
    }
    /// WordBasic distinguishes button commands from queries by pVarResult.
    pub fn command(&self, name: &str) -> Result<()> {
        self.invoke_raw(name, DISPATCH_METHOD, &[], &[], None, false)?;
        Ok(())
    }
    fn invoke_raw(
        &self,
        name: &str,
        flags: DISPATCH_FLAGS,
        args: &[V],
        named: &[(&str, V)],
        put: Option<&V>,
        return_value: bool,
    ) -> Result<V> {
        // Word can reject a request while it is finishing the preceding save.
        // Only retry calls explicitly rejected before execution.
        for attempt in 1..=100 {
            let result = self.invoke_once(name, flags, args, named, put, return_value);
            if attempt == 100
                || !result.as_ref().is_err_and(|e| {
                    e.downcast_ref::<windows::core::Error>().is_some_and(|err| {
                        err.code() == windows::Win32::Foundation::RPC_E_CALL_REJECTED
                    })
                })
            {
                return result;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        unreachable!()
    }
    fn invoke_once(
        &self,
        name: &str,
        flags: DISPATCH_FLAGS,
        args: &[V],
        named: &[(&str, V)],
        put: Option<&V>,
        return_value: bool,
    ) -> Result<V> {
        let mut ids = vec![DISPID_VALUE as i32; named.len() + 1];
        if !name.is_empty() {
            let names: Vec<HSTRING> = std::iter::once(name)
                .chain(named.iter().map(|(s, _)| *s))
                .map(HSTRING::from)
                .collect();
            let strings: Vec<_> = names.iter().map(|s| PCWSTR(s.as_ptr())).collect();
            // SAFETY: both slices have one entry per name and the strings outlive the call.
            unsafe {
                self.0.GetIDsOfNames(
                    &GUID::zeroed(),
                    strings.as_ptr(),
                    strings.len().try_into()?,
                    0,
                    ids.as_mut_ptr(),
                )
            }
            .with_context(|| format!("resolve {names:?}"))?;
        } else {
            ensure!(
                named.is_empty(),
                "default member cannot take named arguments"
            );
        }
        let member = ids.remove(0);
        // DISPPARAMS starts with named values and their DISPIDs, then reversed positional arguments.
        if put.is_some() {
            ids.push(DISPID_PROPERTYPUT);
        }
        let mut values: Vec<_> = put
            .into_iter()
            .chain(named.iter().map(|(_, v)| v))
            .chain(args.iter().rev())
            .map(|v| v.0.clone())
            .collect();
        let params = DISPPARAMS {
            cArgs: values.len().try_into()?,
            cNamedArgs: ids.len().try_into()?,
            rgvarg: values.as_mut_ptr(),
            rgdispidNamedArgs: ids.as_mut_ptr(),
        };
        let mut result = VARIANT::default();
        let mut exception = EXCEPINFO::default();
        let mut arg = u32::MAX;
        // SAFETY: parameters retain owning values through Invoke. EXCEPINFO transfers each
        // string to us, unlike VARIANT the binding does not free these on drop.
        unsafe {
            let status = self.0.Invoke(
                member,
                &GUID::zeroed(),
                0,
                flags,
                &params,
                return_value.then_some(&mut result),
                Some(&mut exception),
                Some(&mut arg),
            );
            if let Some(fill) = exception.pfnDeferredFillIn {
                let _ = fill(&mut exception);
            }
            let source = ManuallyDrop::take(&mut exception.bstrSource);
            let description = ManuallyDrop::take(&mut exception.bstrDescription);
            ManuallyDrop::drop(&mut exception.bstrHelpFile);
            status.with_context(|| {
                let position = if arg < params.cArgs {
                    format!(" at rgvarg[{arg}]")
                } else {
                    String::new()
                };
                format!(
                    "Invoke {name}{position} ({:#x}) {source} {description}",
                    exception.scode
                )
            })?;
            if result.vt().contains(VT_BYREF) {
                let mut owned = VARIANT::default();
                VariantCopyInd(&mut owned, &result)?;
                result = owned;
            }
        }
        Ok(V(result, Some(self.1.clone())))
    }
}

impl V {
    const fn special(vt: VARENUM, scode: i32) -> Self {
        Self(
            VARIANT {
                Anonymous: VARIANT_0 {
                    Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                        vt,
                        wReserved1: 0,
                        wReserved2: 0,
                        wReserved3: 0,
                        Anonymous: VARIANT_0_0_0 { scode },
                    }),
                },
            },
            None,
        )
    }

    #[expect(
        non_upper_case_globals,
        reason = "Automation sentinel used as a literal argument"
    )]
    pub const Missing: Self = Self::special(VT_ERROR, DISP_E_PARAMNOTFOUND.0);
    #[expect(
        non_upper_case_globals,
        reason = "Automation sentinel used as a literal argument"
    )]
    pub const Empty: Self = Self::special(VT_EMPTY, 0);
    #[expect(
        non_upper_case_globals,
        reason = "Automation sentinel used as a literal argument"
    )]
    pub const Null: Self = Self::special(VT_NULL, 0);

    pub fn is_empty(&self) -> bool {
        match self.0.vt() {
            VT_EMPTY | VT_NULL => true,
            // Hangul terminates linked lists with a null interface pointer.
            VT_DISPATCH => unsafe { self.0.Anonymous.Anonymous.Anonymous.pdispVal.is_none() },
            VT_UNKNOWN => unsafe { self.0.Anonymous.Anonymous.Anonymous.punkVal.is_none() },
            _ => false,
        }
    }

    pub fn error_code(&self) -> Option<i32> {
        // SAFETY: the discriminant selects the scode field.
        (self.0.vt() == VT_ERROR).then(|| unsafe { self.0.Anonymous.Anonymous.Anonymous.scode })
    }

    pub fn object(&self) -> Result<Com> {
        let dispatch = if self.0.vt() == VT_UNKNOWN {
            IUnknown::try_from(&self.0)?.cast()?
        } else {
            IDispatch::try_from(&self.0)?
        };
        Ok(Com(
            dispatch,
            self.1.clone().context("missing COM apartment")?,
        ))
    }

    pub fn string(&self) -> Result<String> {
        let mut converted = VARIANT::default();
        // SAFETY: read only BSTR variants. Keep embedded NULs (Office text is length-prefixed).
        unsafe {
            let value = if self.0.vt() == VT_BSTR {
                &self.0
            } else {
                VariantChangeType(&mut converted, &self.0, VARIANT_NOVALUEPROP, VT_BSTR)?;
                &converted
            };
            Ok(value.Anonymous.Anonymous.Anonymous.bstrVal.to_string())
        }
    }

    pub fn i32(&self) -> Result<i32> {
        Ok(i32::try_from(&self.0)?)
    }

    pub fn f64(&self) -> Result<f64> {
        Ok(f64::try_from(&self.0)?)
    }

    pub fn bool(&self) -> Result<bool> {
        // Hangul returns +1 for true. Read nonzero VARIANT_BOOL values directly.
        if self.0.vt() == VT_BOOL {
            return Ok(unsafe { self.0.Anonymous.Anonymous.Anonymous.boolVal.0 != 0 });
        }
        Ok(bool::try_from(&self.0)?)
    }

    pub fn json(&self) -> Result<Value> {
        let value = match self.0.vt() {
            VT_BSTR => json!(self.string()?),
            VT_BOOL => json!(self.bool()?),
            VT_UI1 | VT_UI2 | VT_UI4 | VT_UI8 | VT_UINT => json!(u64::try_from(&self.0)?),
            VT_I1 | VT_I2 | VT_I4 | VT_I8 | VT_INT => json!(i64::try_from(&self.0)?),
            VT_R4 | VT_R8 | VT_CY | VT_DECIMAL => json!(self.f64()?),
            VT_DATE => json!(unsafe { self.0.Anonymous.Anonymous.Anonymous.date }),
            VT_ERROR => json!(self.error_code()),
            VT_EMPTY | VT_NULL => return Ok(Value::Null),
            kind => anyhow::bail!("unsupported scalar {kind:?}"),
        };
        ensure!(!value.is_null(), "invalid numeric value");
        Ok(value)
    }
}

macro_rules! scalar {
    ($($t:ty),*) => {$(
        impl From<$t> for V {
            fn from(value: $t) -> Self { Self(VARIANT::from(value), None) }
        }
    )*};
}
scalar!(bool, i8, i16, i32, i64, u8, u16, u32, u64, f32, f64, &str);

impl From<usize> for V {
    fn from(value: usize) -> Self {
        i32::try_from(value)
            .map(Self::from)
            .unwrap_or_else(|_| Self::from(value as u64))
    }
}

impl From<String> for V {
    fn from(value: String) -> Self {
        Self::from(value.as_str())
    }
}

impl From<&String> for V {
    fn from(value: &String) -> Self {
        Self::from(value.as_str())
    }
}

impl From<Com> for V {
    fn from(value: Com) -> Self {
        Self(value.0.into(), Some(value.1))
    }
}

impl From<&Com> for V {
    fn from(value: &Com) -> Self {
        value.clone().into()
    }
}

/// Cancel stalled Automation calls during startup, before the caller has a
/// verified process handle. Never guess ownership from a process name.
pub(crate) fn with_startup_deadline<T>(
    timeout: std::time::Duration,
    start: impl FnOnce() -> Result<T>,
) -> Result<T> {
    use std::{sync::mpsc, thread};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    struct Cancellation;
    impl Drop for Cancellation {
        fn drop(&mut self) {
            unsafe {
                let _ = CoDisableCallCancellation(None);
            }
        }
    }
    // The extra initialization is balanced here. Any returned Com continues
    // to own its own apartment reference through the last interface release.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    let _apartment = Apartment;
    unsafe {
        CoEnableCallCancellation(None)?;
    }
    let _cancel = Cancellation;
    let id = unsafe { GetCurrentThreadId() };
    thread::scope(|scope| {
        let (done, rx) = mpsc::channel::<()>();
        let timer = scope.spawn(move || {
            if matches!(
                rx.recv_timeout(timeout),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                unsafe {
                    let _ = CoCancelCall(id, 0);
                }
                return false;
            }
            true
        });
        let result = start();
        drop(done);
        ensure!(timer.join().unwrap_or(false), "Office startup timed out");
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary() -> Result<()> {
        let dict = Com::create("Scripting.Dictionary")?;
        dict.set("CompareMode", 1)?;
        dict.call("Add", &["Key".into(), "한글\0end".into()])?;
        assert_eq!(dict.get("Count")?.i32()?, 1);
        assert!(dict.call("Exists", &["key".into()])?.bool()?);
        assert_eq!(dict.item(&["KEY".into()])?.string()?, "한글\0end");
        dict.set_at("Item", &["Key".into()], 7)?;
        assert_eq!(dict.at("Item", &["key".into()])?.json()?, 7);
        assert!(dict.call("Add", &["Key".into(), 1.into()]).is_err());
        assert!(dict.get("NoSuchMember").is_err());
        assert_eq!(V::Empty.json()?, Value::Null);
        assert!(V::from(f64::NAN).json().is_err());
        let wrapped = V::from(dict);
        assert!(wrapped.json().is_err());
        assert_eq!(wrapped.object()?.get("Count")?.i32()?, 1);
        Ok(())
    }
}
