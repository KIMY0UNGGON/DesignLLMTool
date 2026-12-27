//! HwpObject.tlb declares KeyIndicator with eight [out] parameters.
use super::*;
use windows::core::BSTR;
impl Com {
    pub(crate) fn printed_page(&self) -> Result<i32> {
        let mut values = [0_i32; 6];
        let mut overwrite = 0_i16;
        let mut control = BSTR::new();
        // SAFETY: the type of each pointer matches the installed IHwpObject type library.
        // VariantCopy preserves byref pointers. All storage lives until Invoke returns.
        // The output BSTR is owned by control and is freed once on return.
        let byref = |vt, ptr| {
            let mut value = V::special(VT_BYREF | vt, 0);
            unsafe {
                (*value.0.Anonymous.Anonymous).Anonymous.byref = ptr;
            }
            value
        };
        let mut args = values
            .iter_mut()
            .map(|p| byref(VT_I4, std::ptr::from_mut(p).cast()))
            .collect::<Vec<_>>();
        args.push(byref(VT_I2, std::ptr::from_mut(&mut overwrite).cast()));
        args.push(byref(VT_BSTR, std::ptr::from_mut(&mut control).cast()));
        ensure!(
            self.call("KeyIndicator", &args)?.bool()?,
            "KeyIndicator failed"
        );
        Ok(values[2])
    }
}
