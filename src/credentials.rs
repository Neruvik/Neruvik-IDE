//! Passwords in the system's credential store (macOS Keychain, Windows Credential
//! Manager), under a service name per kind of connection.

/// An entry of the credential store.
///
/// # Errors
///
/// Fails on systems without a supported store, or when the store refuses the entry.
pub fn entry(service: &str, account: &str) -> Result<keyring::Entry, String> {
    if !cfg!(any(target_os = "macos", target_os = "windows")) {
        return Err(t!("credentials.error.unsupported").into_owned());
    }
    keyring::Entry::new(service, account)
        .map_err(|e| t!("credentials.error.store", error = e).into_owned())
}

/// The password saved for `account`. One saved under `legacy`, the service name from
/// before the rename, moves to `service` the first time it is read.
///
/// # Errors
///
/// Fails when neither service has a password for the account.
pub fn password(service: &str, legacy: &str, account: &str) -> Result<String, String> {
    let current = entry(service, account)?;
    let error = match current.get_password() {
        Ok(password) => return Ok(password),
        Err(error) => error,
    };
    let old = entry(legacy, account)?;
    let Ok(password) = old.get_password() else {
        return Err(t!("credentials.error.store", error = error).into_owned());
    };
    if current.set_password(&password).is_ok() {
        // The copy is safe under the new name; a leftover old entry is only clutter.
        let _ = old.delete_credential();
    }
    Ok(password)
}
