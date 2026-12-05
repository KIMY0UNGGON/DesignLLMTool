use windows::Win32::Foundation::RECT;

pub(super) fn sync_bounds<E>(last: &mut (i32, i32), current: (i32, i32), apply: impl FnOnce(RECT) -> Result<(), E>) -> Result<(), E> {
    if *last != current {
        apply(RECT { left: 0, top: 0, right: current.0, bottom: current.1 })?;
        *last = current;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_during_initialization_is_applied_and_failure_can_retry() {
        let mut last = (800, 600);
        let current = (1100, 700);
        assert_eq!(sync_bounds(&mut last, current, |_| Err("failed")), Err("failed"));
        assert_eq!(last, (800, 600));
        let mut applied = None;
        sync_bounds(&mut last, current, |rect| { applied = Some(rect); Ok::<_, ()>(()) }).unwrap();
        let rect = applied.unwrap();
        assert_eq!((rect.right, rect.bottom), current);
        assert_eq!(last, current);
    }

    #[test]
    fn first_bounds_sync_applies_even_without_a_resize() {
        let mut last = (0, 0);
        let mut applied = None;
        sync_bounds(&mut last, (800, 600), |rect| { applied = Some(rect); Ok::<_, ()>(()) }).unwrap();
        assert_eq!(applied, Some(RECT { left: 0, top: 0, right: 800, bottom: 600 }));
    }
}
