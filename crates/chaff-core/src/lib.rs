//! Core engine stub for Chaff ("Separate your memories from the chaff").

/// Workspace stub version marker prior to domain implementation.
pub const WORKSPACE_READY: bool = true;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_stub_compiles() {
        assert!(WORKSPACE_READY);
    }
}
