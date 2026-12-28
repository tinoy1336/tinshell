//! PAM authentication through system libpam.
//! The lock screen and greeter link this wrapper against libpam; the conversation
//! callback answers echo-off prompts with the password and echo-on with the user.

#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;

const PAM_SUCCESS: c_int = 0;
const PAM_SYSTEM_ERR: c_int = 4;
const PAM_AUTH_ERR: c_int = 7;
const PAM_CRED_INSUFFICIENT: c_int = 8;
const PAM_AUTHINFO_UNAVAIL: c_int = 9;
const PAM_USER_UNKNOWN: c_int = 10;
const PAM_MAXTRIES: c_int = 11;
const PAM_NEW_AUTHTOK_REQD: c_int = 12;
const PAM_ACCT_EXPIRED: c_int = 13;
const PAM_CRED_EXPIRED: c_int = 16;
const PAM_CONV_ERR: c_int = 19;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_ERROR_MSG: c_int = 3;
const PAM_TEXT_INFO: c_int = 4;

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

/// # Safety
/// Called by libpam with a valid message array and response pointer owned by the call.
type ConversationFn = unsafe extern "C" fn(
    num_msg: c_int,
    msg: *const *const PamMessage,
    resp: *mut *mut PamResponse,
    appdata_ptr: *mut c_void,
) -> c_int;

#[repr(C)]
struct PamConversation {
    conv: Option<ConversationFn>,
    appdata_ptr: *mut c_void,
}

#[link(name = "pam")]
// SAFETY: function signatures match the libpam ABI.
unsafe extern "C" {
    fn pam_start(
        service_name: *const c_char,
        user: *const c_char,
        pam_conversation: *const PamConversation,
        pamh: *mut *mut c_void,
    ) -> c_int;
    fn pam_authenticate(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_acct_mgmt(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(pamh: *mut c_void, pam_status: c_int) -> c_int;
    fn pam_strerror(pamh: *mut c_void, errnum: c_int) -> *const c_char;
}

struct PamHandle {
    raw: *mut c_void,
    status: c_int,
}

impl PamHandle {
    /// Starts a PAM transaction. `Ok(None)` means libpam returned success with
    /// a null handle.
    fn start(
        service: &CStr,
        user: &CStr,
        conversation: &PamConversation,
    ) -> Result<Option<Self>, c_int> {
        let mut raw = ptr::null_mut();
        // SAFETY: service and user are NUL-terminated, the conversation appdata
        // outlives the handle, and raw is a writable out-pointer.
        let code = unsafe { pam_start(service.as_ptr(), user.as_ptr(), conversation, &mut raw) };
        if code != PAM_SUCCESS {
            return Err(code);
        }
        if raw.is_null() {
            return Ok(None);
        }
        Ok(Some(Self {
            raw,
            status: PAM_SUCCESS,
        }))
    }

    fn authenticate(&mut self) -> c_int {
        // SAFETY: handle came from pam_start and has not been ended.
        unsafe { pam_authenticate(self.raw, 0) }
    }

    fn account_check(&mut self) -> c_int {
        // SAFETY: handle came from pam_start and has not been ended.
        unsafe { pam_acct_mgmt(self.raw, 0) }
    }
}

impl Drop for PamHandle {
    fn drop(&mut self) {
        // SAFETY: consumes the live handle once with its final status.
        unsafe { pam_end(self.raw, self.status) };
    }
}

/// Whether account management runs after a successful authentication.
/// A service whose PAM stack defines only `auth` lines has no account stack;
/// calling `pam_acct_mgmt` falls through to `/etc/pam.d/other` and denies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountCheck {
    Skip,
    AfterAuth,
}

/// Prompt styles in the PAM conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptStyle {
    EchoOff,
    EchoOn,
    ErrorMsg,
    TextInfo,
    Unknown(i32),
}

impl PromptStyle {
    pub fn from_code(code: c_int) -> Self {
        match code {
            PAM_PROMPT_ECHO_OFF => PromptStyle::EchoOff,
            PAM_PROMPT_ECHO_ON => PromptStyle::EchoOn,
            PAM_ERROR_MSG => PromptStyle::ErrorMsg,
            PAM_TEXT_INFO => PromptStyle::TextInfo,
            other => PromptStyle::Unknown(other),
        }
    }

    /// Text answer for a prompt style, or `None` for an informational prompt
    /// or an unknown style.
    pub fn answer(self, credentials: &PamCredentials) -> Option<&str> {
        match self {
            PromptStyle::EchoOff => Some(&credentials.password),
            PromptStyle::EchoOn => Some(&credentials.username),
            PromptStyle::ErrorMsg | PromptStyle::TextInfo | PromptStyle::Unknown(_) => None,
        }
    }
}

/// Credentials supplied to PAM prompts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PamCredentials {
    pub username: String,
    pub password: String,
}

/// Classified PAM result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PamOutcome {
    Success,
    AuthFailed,
    CredInsufficient,
    AuthInfoUnavailable,
    UserUnknown,
    MaxTries,
    NewAuthTokenRequired,
    AccountExpired,
    CredentialsExpired,
    ConversationError,
    SystemError,
    Other(i32),
}

/// PAM outcome with its raw return code and libpam error text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PamReport {
    pub outcome: PamOutcome,
    pub code: i32,
    pub message: String,
}

impl PamOutcome {
    pub fn from_code(code: c_int) -> Self {
        match code {
            PAM_SUCCESS => PamOutcome::Success,
            PAM_AUTH_ERR => PamOutcome::AuthFailed,
            PAM_CRED_INSUFFICIENT => PamOutcome::CredInsufficient,
            PAM_AUTHINFO_UNAVAIL => PamOutcome::AuthInfoUnavailable,
            PAM_USER_UNKNOWN => PamOutcome::UserUnknown,
            PAM_MAXTRIES => PamOutcome::MaxTries,
            PAM_NEW_AUTHTOK_REQD => PamOutcome::NewAuthTokenRequired,
            PAM_ACCT_EXPIRED => PamOutcome::AccountExpired,
            PAM_CRED_EXPIRED => PamOutcome::CredentialsExpired,
            PAM_CONV_ERR => PamOutcome::ConversationError,
            PAM_SYSTEM_ERR => PamOutcome::SystemError,
            other => PamOutcome::Other(other),
        }
    }

    pub fn is_success(&self) -> bool {
        matches!(self, PamOutcome::Success)
    }
}

/// libpam error text for a return code.
pub fn strerror(code: c_int) -> String {
    // SAFETY: pam_strerror accepts a null handle and returns a static string or null.
    let pointer = unsafe { pam_strerror(ptr::null_mut(), code) };
    if pointer.is_null() {
        return format!("PAM error {code}");
    }
    // SAFETY: non-null result is a NUL-terminated libpam static string.
    unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .to_string()
}

/// Authenticate a user against a PAM service and check account validity.
pub fn authenticate(service: &str, credentials: &PamCredentials) -> PamOutcome {
    authenticate_detailed(service, credentials).outcome
}

/// Authenticate a user without running the account stage.
pub fn authenticate_only(service: &str, credentials: &PamCredentials) -> PamOutcome {
    authenticate_only_detailed(service, credentials).outcome
}

/// Authenticate a user and return the raw PAM code and libpam error text with
/// the classified outcome, running the account stage after a valid password.
pub fn authenticate_detailed(service: &str, credentials: &PamCredentials) -> PamReport {
    authenticate_detailed_with(service, credentials, AccountCheck::AfterAuth)
}

/// Authenticate a user and return the PAM report without running the account
/// stage, matching one-shot `pam_authenticate` behaviour.
pub fn authenticate_only_detailed(service: &str, credentials: &PamCredentials) -> PamReport {
    authenticate_detailed_with(service, credentials, AccountCheck::Skip)
}

/// Authenticate a user with an explicit account-stage policy.
pub fn authenticate_detailed_with(
    service: &str,
    credentials: &PamCredentials,
    account_check: AccountCheck,
) -> PamReport {
    let Ok(service_c) = CString::new(service) else {
        return system_error_report();
    };
    let Ok(user_c) = CString::new(credentials.username.as_str()) else {
        return system_error_report();
    };
    let mut appdata = ConversationData {
        username: credentials.username.clone(),
        password: credentials.password.clone(),
        messages: Vec::new(),
    };
    let conversation = PamConversation {
        conv: Some(conversation_callback),
        appdata_ptr: (&mut appdata as *mut ConversationData).cast::<c_void>(),
    };
    let mut session = match PamHandle::start(&service_c, &user_c, &conversation) {
        Err(start_code) => {
            return PamReport {
                outcome: PamOutcome::from_code(start_code),
                code: start_code,
                message: strerror(start_code),
            };
        }
        Ok(None) => {
            return PamReport {
                outcome: PamOutcome::from_code(PAM_SUCCESS),
                code: PAM_SUCCESS,
                message: strerror(PAM_SYSTEM_ERR),
            };
        }
        Ok(Some(session)) => session,
    };
    let auth_code = session.authenticate();
    let final_code = complete_authentication(auth_code, account_check, || session.account_check());
    session.status = final_code;
    drop(session);
    finish_report(final_code, appdata.messages)
}

fn system_error_report() -> PamReport {
    PamReport {
        outcome: PamOutcome::SystemError,
        code: PAM_SYSTEM_ERR,
        message: strerror(PAM_SYSTEM_ERR),
    }
}

fn complete_authentication(
    auth_code: c_int,
    account_check: AccountCheck,
    account: impl FnOnce() -> c_int,
) -> c_int {
    if auth_code == PAM_SUCCESS && account_check == AccountCheck::AfterAuth {
        account()
    } else {
        auth_code
    }
}

fn finish_report(final_code: c_int, messages: Vec<String>) -> PamReport {
    let message = if messages.is_empty() {
        strerror(final_code)
    } else {
        messages.join(" ")
    };
    PamReport {
        outcome: PamOutcome::from_code(final_code),
        code: final_code,
        message,
    }
}

struct ConversationData {
    username: String,
    password: String,
    messages: Vec<String>,
}

fn prompt_text(style: PromptStyle) -> bool {
    matches!(style, PromptStyle::ErrorMsg | PromptStyle::TextInfo)
}

fn prompt_answer(style: PromptStyle, data: &ConversationData) -> Option<Option<&str>> {
    match style {
        PromptStyle::EchoOff => Some(Some(data.password.as_str())),
        PromptStyle::EchoOn => Some(Some(data.username.as_str())),
        PromptStyle::ErrorMsg | PromptStyle::TextInfo => Some(None),
        PromptStyle::Unknown(_) => None,
    }
}

/// Owns a `calloc` allocated PAM response array and frees every initialized
/// response slot unless ownership is handed to libpam with `into_raw`.
struct ResponseArray {
    raw: *mut PamResponse,
    capacity: usize,
    filled: usize,
}

impl ResponseArray {
    fn zeroed(count: usize) -> Option<Self> {
        // SAFETY: calloc returns zeroed storage for count PamResponse slots or null.
        let raw = unsafe { libc::calloc(count, std::mem::size_of::<PamResponse>()) }
            .cast::<PamResponse>();
        if raw.is_null() {
            return None;
        }
        Some(Self {
            raw,
            capacity: count,
            filled: 0,
        })
    }

    fn set_response(&mut self, index: usize, answer: Option<&str>) -> bool {
        assert!(index < self.capacity, "response slot out of bounds");
        self.filled = self.filled.max(index + 1);
        let resp = match answer {
            Some(text) => dup_c_string(text),
            None => ptr::null_mut(),
        };
        let allocated = answer.is_none() || !resp.is_null();
        // SAFETY: index is inside the live calloc allocation and its slot is zeroed.
        let response = unsafe { &mut *self.raw.add(index) };
        response.resp_retcode = 0;
        response.resp = resp;
        allocated
    }

    fn into_raw(mut self) -> *mut PamResponse {
        let raw = self.raw;
        self.raw = ptr::null_mut();
        self.filled = 0;
        raw
    }
}

impl Drop for ResponseArray {
    fn drop(&mut self) {
        if self.raw.is_null() {
            return;
        }
        for index in 0..self.filled {
            // SAFETY: index < filled and slots up to filled were initialized through slot().
            let response = unsafe { &*self.raw.add(index) };
            if !response.resp.is_null() {
                // SAFETY: each non-null response string came from dup_c_string's malloc.
                unsafe { libc::free(response.resp.cast::<c_void>()) };
            }
        }
        // SAFETY: raw is the calloc allocation owned by this array.
        unsafe { libc::free(self.raw.cast::<c_void>()) };
    }
}

/// # Safety
/// libpam passes a live message array, a writable response pointer and the
/// `ConversationData` registered in the conversation.
unsafe extern "C" fn conversation_callback(
    num_msg: c_int,
    msg: *const *const PamMessage,
    resp: *mut *mut PamResponse,
    appdata_ptr: *mut c_void,
) -> c_int {
    if num_msg <= 0 || msg.is_null() || resp.is_null() || appdata_ptr.is_null() {
        return PAM_CONV_ERR;
    }
    // SAFETY: appdata_ptr points to the live ConversationData registered by authenticate_detailed_with.
    let data = unsafe { &mut *(appdata_ptr as *mut ConversationData) };
    let count = num_msg as usize;
    let Some(mut responses) = ResponseArray::zeroed(count) else {
        return PAM_CONV_ERR;
    };
    for index in 0..count {
        // SAFETY: libpam supplied count valid message pointers; each non-null pointer is live for this call.
        let message = unsafe { msg.add(index).as_ref().and_then(|pointer| pointer.as_ref()) };
        let Some(message) = message else {
            return PAM_CONV_ERR;
        };
        let style = PromptStyle::from_code(message.msg_style);
        if prompt_text(style) && !message.msg.is_null() {
            // SAFETY: non-null message.msg is a NUL-terminated string owned by libpam for this call.
            let text = unsafe { CStr::from_ptr(message.msg) }.to_string_lossy();
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                data.messages.push(trimmed.to_string());
            }
        }
        let Some(answer) = prompt_answer(style, data) else {
            return PAM_CONV_ERR;
        };
        if !responses.set_response(index, answer) {
            return PAM_CONV_ERR;
        }
    }
    // SAFETY: resp is a writable out-pointer supplied by libpam.
    unsafe {
        *resp = responses.into_raw();
    }
    PAM_SUCCESS
}

fn dup_c_string(text: &str) -> *mut c_char {
    let bytes = text.as_bytes();
    // SAFETY: malloc returns a writable block of bytes.len() + 1 or null.
    let pointer = unsafe { libc::malloc(bytes.len() + 1) } as *mut c_char;
    if pointer.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: pointer has room for bytes and the trailing NUL.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast::<u8>(), bytes.len());
        *pointer.cast::<u8>().add(bytes.len()) = 0;
    }
    pointer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_styles_map_to_answers() {
        let credentials = PamCredentials {
            username: "alice".into(),
            password: "secret".into(),
        };
        assert_eq!(
            PromptStyle::from_code(PAM_PROMPT_ECHO_OFF).answer(&credentials),
            Some("secret")
        );
        assert_eq!(
            PromptStyle::from_code(PAM_PROMPT_ECHO_ON).answer(&credentials),
            Some("alice")
        );
        assert_eq!(
            PromptStyle::from_code(PAM_ERROR_MSG).answer(&credentials),
            None
        );
        assert_eq!(
            PromptStyle::from_code(PAM_TEXT_INFO).answer(&credentials),
            None
        );
        assert_eq!(PromptStyle::from_code(99).answer(&credentials), None);
        assert_eq!(PromptStyle::from_code(99), PromptStyle::Unknown(99));
    }

    #[test]
    fn pam_codes_classify_to_documented_outcomes() {
        assert_eq!(PamOutcome::from_code(0), PamOutcome::Success);
        assert!(PamOutcome::from_code(0).is_success());
        assert_eq!(PamOutcome::from_code(7), PamOutcome::AuthFailed);
        assert_eq!(PamOutcome::from_code(8), PamOutcome::CredInsufficient);
        assert_eq!(PamOutcome::from_code(9), PamOutcome::AuthInfoUnavailable);
        assert_eq!(PamOutcome::from_code(10), PamOutcome::UserUnknown);
        assert_eq!(PamOutcome::from_code(11), PamOutcome::MaxTries);
        assert_eq!(PamOutcome::from_code(12), PamOutcome::NewAuthTokenRequired);
        assert_eq!(PamOutcome::from_code(13), PamOutcome::AccountExpired);
        assert_eq!(PamOutcome::from_code(16), PamOutcome::CredentialsExpired);
        assert_eq!(PamOutcome::from_code(19), PamOutcome::ConversationError);
        assert_eq!(PamOutcome::from_code(4), PamOutcome::SystemError);
        assert_eq!(PamOutcome::from_code(3), PamOutcome::Other(3));
        assert!(!PamOutcome::from_code(7).is_success());
    }

    #[test]
    fn authenticate_only_skips_account_stage_and_keeps_auth_failure() {
        let mut account_called = false;
        let success = complete_authentication(PAM_SUCCESS, AccountCheck::Skip, || {
            account_called = true;
            PAM_ACCT_EXPIRED
        });
        assert_eq!(success, PAM_SUCCESS);
        assert!(!account_called);
        let report = finish_report(success, Vec::new());
        assert!(report.outcome.is_success());

        let failed = complete_authentication(PAM_AUTH_ERR, AccountCheck::Skip, || {
            account_called = true;
            PAM_SUCCESS
        });
        assert_eq!(failed, PAM_AUTH_ERR);
        assert!(!account_called);
        let report = finish_report(failed, vec!["Authentication failure".into()]);
        assert_eq!(report.outcome, PamOutcome::AuthFailed);
        assert_eq!(report.code, PAM_AUTH_ERR);
        assert_eq!(report.message, "Authentication failure");
    }

    #[test]
    fn account_stage_outcomes_expire_and_lock_in_greetd_flow() {
        let expired =
            complete_authentication(PAM_SUCCESS, AccountCheck::AfterAuth, || PAM_ACCT_EXPIRED);
        assert_eq!(expired, PAM_ACCT_EXPIRED);
        assert_eq!(PamOutcome::from_code(expired), PamOutcome::AccountExpired);
        let new_token = complete_authentication(PAM_SUCCESS, AccountCheck::AfterAuth, || {
            PAM_NEW_AUTHTOK_REQD
        });
        assert_eq!(
            PamOutcome::from_code(new_token),
            PamOutcome::NewAuthTokenRequired
        );
        let locked = complete_authentication(PAM_SUCCESS, AccountCheck::AfterAuth, || PAM_AUTH_ERR);
        assert_eq!(PamOutcome::from_code(locked), PamOutcome::AuthFailed);
        let wrong_password = complete_authentication(PAM_AUTH_ERR, AccountCheck::AfterAuth, || {
            panic!("account stage must not run after a failed password")
        });
        assert_eq!(wrong_password, PAM_AUTH_ERR);
    }

    #[test]
    fn missing_service_does_not_authenticate() {
        let credentials = PamCredentials {
            username: "tinshell-no-such-user".into(),
            password: "x".into(),
        };
        let outcome = authenticate("tinshell-missing-service", &credentials);
        assert!(!outcome.is_success());
    }

    #[test]
    fn conversation_records_error_messages_and_answers_echo_off() {
        let prompt = CString::new("Account locked").unwrap();
        let password_prompt = CString::new("Password:").unwrap();
        let messages = [
            PamMessage {
                msg_style: PAM_ERROR_MSG,
                msg: prompt.as_ptr(),
            },
            PamMessage {
                msg_style: PAM_PROMPT_ECHO_OFF,
                msg: password_prompt.as_ptr(),
            },
        ];
        let pointers: Vec<*const PamMessage> = messages.iter().map(|m| m as *const _).collect();
        let mut data = ConversationData {
            username: "alice".into(),
            password: "secret".into(),
            messages: Vec::new(),
        };
        let mut responses: *mut PamResponse = ptr::null_mut();
        // SAFETY: pointers, responses and data are live stack values for the call.
        let rc = unsafe {
            conversation_callback(
                pointers.len() as c_int,
                pointers.as_ptr(),
                &mut responses,
                (&mut data as *mut ConversationData).cast::<c_void>(),
            )
        };
        assert_eq!(rc, PAM_SUCCESS);
        assert_eq!(data.messages, vec!["Account locked".to_string()]);
        assert!(!responses.is_null());
        // SAFETY: responses is the calloc array with two filled slots.
        unsafe {
            let second = &*responses.add(1);
            assert!(!second.resp.is_null());
            assert_eq!(CStr::from_ptr(second.resp).to_str().unwrap(), "secret");
            let mut count = 0;
            while count < 2 {
                let response = &mut *responses.add(count);
                if !response.resp.is_null() {
                    libc::free(response.resp.cast::<c_void>());
                }
                count += 1;
            }
            libc::free(responses.cast::<c_void>());
        }
    }

    #[test]
    fn conversation_rejects_unknown_style_and_cleans_previous_responses() {
        let notice = CString::new("Notice").unwrap();
        let messages = [
            PamMessage {
                msg_style: PAM_TEXT_INFO,
                msg: notice.as_ptr(),
            },
            PamMessage {
                msg_style: 99,
                msg: ptr::null(),
            },
        ];
        let pointers: Vec<*const PamMessage> = messages.iter().map(|m| m as *const _).collect();
        let mut data = ConversationData {
            username: "alice".into(),
            password: "secret".into(),
            messages: Vec::new(),
        };
        let mut responses: *mut PamResponse = ptr::null_mut();
        // SAFETY: pointers, responses and data are live stack values for the call.
        let rc = unsafe {
            conversation_callback(
                pointers.len() as c_int,
                pointers.as_ptr(),
                &mut responses,
                (&mut data as *mut ConversationData).cast::<c_void>(),
            )
        };
        assert_eq!(rc, PAM_CONV_ERR);
        assert_eq!(data.messages, vec!["Notice".to_string()]);
        assert!(responses.is_null());
    }

    #[test]
    fn detailed_authentication_reports_libpam_error_text() {
        let credentials = PamCredentials {
            username: "tinshell-no-such-user".into(),
            password: "x".into(),
        };
        let report = authenticate_detailed("tinshell-missing-service", &credentials);
        assert!(!report.outcome.is_success());
        assert_ne!(report.code, 0);
        assert!(!report.message.is_empty());
        assert!(!strerror(PAM_AUTH_ERR).is_empty());
    }
}
