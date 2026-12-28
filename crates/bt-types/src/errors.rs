//! Picks the error that explains a failure out of a list of host errors.

/// While an error passes up through callers, each VM or call frame reports it
/// again as `Error(WasmVm|Context, InvalidAction)`. The last error that is not
/// such an echo is the cause. `errors` holds `(is_echo, error)` in time order.
pub fn closest_cause<T>(errors: impl DoubleEndedIterator<Item = (bool, T)>) -> Option<T> {
    let mut newest = None;
    for (is_echo, error) in errors.rev() {
        if !is_echo {
            return Some(error);
        }
        newest.get_or_insert(error);
    }
    newest
}

#[cfg(test)]
mod tests {
    use super::closest_cause;

    #[test]
    fn skips_echoes_and_older_handled_errors() {
        let errors = vec![(false, "handled"), (false, "cause"), (true, "echo")];
        assert_eq!(closest_cause(errors.into_iter()), Some("cause"));
    }

    #[test]
    fn falls_back_to_the_newest_echo() {
        let errors = vec![(true, "first"), (true, "last")];
        assert_eq!(closest_cause(errors.into_iter()), Some("last"));
        assert_eq!(closest_cause(std::iter::empty::<(bool, u8)>()), None);
    }
}
