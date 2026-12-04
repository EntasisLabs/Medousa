use super::Secrets;
use crate::client::{ChatError, Result};
use security_framework::passwords::get_generic_password;
use std::ffi::{CString, c_char};

pub struct Keychain;
const SERVICE: &str = "org.medousa.rndr.chat";
unsafe extern "C" {
    fn chat_keychain_write(
        service: *const c_char,
        account: *const c_char,
        bytes: *const u8,
        count: usize,
    ) -> i32;
}
fn storage_error(status: i32) -> ChatError {
    eprintln!("Medousa Keychain OSStatus {status}");
    ChatError::Storage
}
impl Secrets for Keychain {
    fn read(&self, account: &str) -> Result<Option<Vec<u8>>> {
        match get_generic_password(SERVICE, account) {
            Ok(value) => Ok(Some(value)),
            Err(err) if err.code() == -25300 => Ok(None), // errSecItemNotFound
            Err(err) => Err(storage_error(err.code())),
        }
    }
    fn write(&self, account: &str, value: &[u8]) -> Result<()> {
        let service = CString::new(SERVICE).unwrap();
        let account = CString::new(account).map_err(|_| ChatError::Storage)?;
        let status = unsafe {
            chat_keychain_write(
                service.as_ptr(),
                account.as_ptr(),
                value.as_ptr(),
                value.len(),
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(storage_error(status))
        }
    }
}
