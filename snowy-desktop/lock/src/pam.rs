//! Checks the user's password through PAM, the system's own way. The library is loaded while running, so building the
//! desktop does not need its development files.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr;

const SUCCESS: c_int = 0;
const CONVERSATION_ERROR: c_int = 19;
/// A question whose answer must not be shown: the password.
const PROMPT_ECHO_OFF: c_int = 1;

#[repr(C)]
struct Message {
    style: c_int,
    text: *const c_char,
}

#[repr(C)]
struct Response {
    text: *mut c_char,
    code: c_int,
}

type Converse = unsafe extern "C" fn(c_int, *mut *const Message, *mut *mut Response, *mut c_void) -> c_int;

#[repr(C)]
struct Conversation {
    converse: Converse,
    data: *mut c_void,
}

extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn strdup(text: *const c_char) -> *mut c_char;
}

/// PAM's questions, answered with the password in `data`.
unsafe extern "C" fn answer(count: c_int, messages: *mut *const Message, responses: *mut *mut Response, data: *mut c_void) -> c_int {
    // SAFETY: PAM passes `count` valid messages and the pointer given to `pam_start`; it frees what is allocated here.
    unsafe {
        let Ok(count) = usize::try_from(count) else { return CONVERSATION_ERROR };
        let list = calloc(count.max(1), size_of::<Response>()).cast::<Response>();
        if list.is_null() {
            return CONVERSATION_ERROR;
        }
        for index in 0..count {
            if (**messages.add(index)).style == PROMPT_ECHO_OFF {
                (*list.add(index)).text = strdup(data.cast::<c_char>());
            }
        }
        *responses = list;
        SUCCESS
    }
}

/// Whether the password is right. Takes a second or two if it is wrong; call it away from the main thread.
pub fn check(user: &str, password: &str) -> Result<(), String> {
    let service = ["kde", "login"].into_iter().find(|s| std::path::Path::new("/etc/pam.d").join(s).exists());
    let service = CString::new(service.ok_or("no login service is set up")?).map_err(|e| e.to_string())?;
    let user = CString::new(user).map_err(|e| e.to_string())?;
    let password = CString::new(password).map_err(|_| "The password is incorrect. Try again.".to_owned())?;

    type Start = unsafe extern "C" fn(*const c_char, *const c_char, *const Conversation, *mut *mut c_void) -> c_int;
    type Step = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
    type Text = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;
    // SAFETY: the types above are those of Linux-PAM's headers, and every pointer outlives the calls it is used in.
    unsafe {
        let library = libloading::Library::new("libpam.so.0").map_err(|e| e.to_string())?;
        let find = |e: libloading::Error| e.to_string();
        let start = library.get::<Start>(b"pam_start\0").map_err(find)?;
        let authenticate = library.get::<Step>(b"pam_authenticate\0").map_err(find)?;
        let end = library.get::<Step>(b"pam_end\0").map_err(find)?;
        let explain = library.get::<Text>(b"pam_strerror\0").map_err(find)?;

        let conversation = Conversation { converse: answer, data: password.as_ptr().cast_mut().cast() };
        let mut handle = ptr::null_mut();
        let code = start(service.as_ptr(), user.as_ptr(), &conversation, &mut handle);
        if code != SUCCESS {
            return Err(format!("the login service does not start: {code}"));
        }
        let code = authenticate(handle, 0);
        let reason = CStr::from_ptr(explain(handle, code)).to_string_lossy().into_owned();
        end(handle, code);
        // 7 is a wrong password; anything else is worth telling apart.
        match code {
            SUCCESS => Ok(()),
            7 => Err("The password is incorrect. Try again.".into()),
            _ => Err(reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_reach_pam() {
        let question = Message { style: PROMPT_ECHO_OFF, text: c"Password: ".as_ptr() };
        let information = Message { style: 4, text: c"Hello".as_ptr() };
        let mut messages = [&question as *const Message, &information];
        let mut responses = ptr::null_mut();
        // SAFETY: the same arguments PAM would pass.
        unsafe {
            let code = answer(2, messages.as_mut_ptr(), &mut responses, c"secret".as_ptr().cast_mut().cast());
            assert_eq!(code, SUCCESS);
            assert_eq!(CStr::from_ptr((*responses).text), c"secret");
            assert!((*responses.add(1)).text.is_null());
        }
    }

    #[test]
    fn nobody_gets_in() {
        // A user that does not exist, so that no real account counts a failed attempt.
        assert!(check("snowy-test-nobody", "wrong").is_err());
    }
}
