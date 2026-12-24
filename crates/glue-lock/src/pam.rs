//! Checking who the user is with PAM: by the password, and where it is set
//! up by something that needs no typing (a security key). libpam is called
//! directly: the handful of functions and structures needed are declared
//! here.

use std::cell::Cell;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::ptr;

// Return values of libpam (Linux-PAM's `_pam_types.h`).
const PAM_SUCCESS: c_int = 0;
const PAM_BUF_ERR: c_int = 5;
const PAM_AUTH_ERR: c_int = 7;
const PAM_CONV_ERR: c_int = 19;

// The kinds of message that ask for an answer.
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;

/// Most messages a module may send in one call of the conversation.
const PAM_MAX_NUM_MSG: c_int = 32;

/// `pam_setcred` flag: extend the lifetime of the credentials there are.
const PAM_REFRESH_CRED: c_int = 0x10;

/// PAM services to check the password with, best first: glue-lock's own,
/// then the one of swaylock (what glue locked with before, so it is set up
/// where glue was installed by its older instructions), then the one every
/// system has.
const SERVICES: [&CStr; 3] = [c"glue-lock", c"swaylock", c"login"];

/// PAM service of the check that needs no typing: a security key to touch,
/// say. Optional; its rules must hold nothing that asks for a password.
const KEY_SERVICE: &CStr = c"glue-lock-key";

/// Where the rules of a service may be.
const SERVICE_DIRS: [&str; 3] = ["/etc/pam.d", "/usr/lib/pam.d", "/usr/etc/pam.d"];

/// `struct pam_message`: what a module says or asks.
#[repr(C)]
struct Message {
    style: c_int,
    text: *const c_char,
}

/// `struct pam_response`: the answer to one message.
// The fields are only written here; libpam is what reads them.
#[allow(dead_code)]
#[repr(C)]
struct Response {
    text: *mut c_char,
    /// Not used by PAM; stays zero.
    retcode: c_int,
}

/// The function PAM calls to talk to the user.
type Converse = extern "C" fn(c_int, *mut *const Message, *mut *mut Response, *mut c_void) -> c_int;

/// `struct pam_conv`.
#[repr(C)]
struct Conversation {
    converse: Converse,
    data: *mut c_void,
}

/// `pam_handle_t`, only ever seen through a pointer.
#[repr(C)]
struct Handle {
    _opaque: [u8; 0],
}

#[link(name = "pam")]
extern "C" {
    fn pam_start(
        service: *const c_char,
        user: *const c_char,
        conversation: *const Conversation,
        handle: *mut *mut Handle,
    ) -> c_int;

    fn pam_authenticate(handle: *mut Handle, flags: c_int) -> c_int;
    fn pam_setcred(handle: *mut Handle, flags: c_int) -> c_int;
    fn pam_end(handle: *mut Handle, status: c_int) -> c_int;
    fn pam_strerror(handle: *mut Handle, error: c_int) -> *const c_char;
}

/// A password on its way to PAM, NUL-terminated. Its bytes are wiped when
/// it is dropped.
pub struct Secret(Vec<u8>);

impl Secret {
    /// `None` for an empty text, which is nothing to check, and for one
    /// with a NUL inside, which cannot be handed to PAM.
    pub fn new(text: &str) -> Option<Secret> {
        if text.is_empty() || text.bytes().any(|b| b == 0) {
            return None;
        }

        let mut bytes = Vec::with_capacity(text.len() + 1);
        bytes.extend_from_slice(text.as_bytes());
        bytes.push(0);
        Some(Secret(bytes))
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        for byte in self.0.iter_mut() {
            // SAFETY: `byte` is a valid, exclusive reference. The write is
            // volatile so that it is not optimized away as a dead store.
            unsafe { ptr::write_volatile(byte, 0) };
        }
    }
}

/// The PAM service to use: the first of [`SERVICES`] that has rules.
///
/// `None` means the screen must not be locked: PAM judges a service without
/// rules by those of `other`, which refuse everybody, and nobody could
/// unlock again.
pub fn service() -> Option<&'static CStr> {
    SERVICES.into_iter().find(|service| has_rules(service))
}

/// The PAM service of the check that needs no typing, where it is set up.
pub fn key_service() -> Option<&'static CStr> {
    has_rules(KEY_SERVICE).then_some(KEY_SERVICE)
}

/// Whether there are rules for a PAM service.
fn has_rules(service: &CStr) -> bool {
    let name = service.to_str().unwrap_or_default();

    SERVICE_DIRS
        .iter()
        .any(|dir| Path::new(dir).join(name).is_file())
}

/// Login name of the user running the program.
pub fn user_name() -> Option<CString> {
    // SAFETY: getpwuid() returns null or a record that stays valid until
    // the next call of its family; the name is copied right away, and this
    // runs at startup, before there are other threads that could make one.
    unsafe {
        let record = libc::getpwuid(libc::getuid());

        if record.is_null() || (*record).pw_name.is_null() {
            return None;
        }

        Some(CStr::from_ptr((*record).pw_name).to_owned())
    }
}

/// What the conversation of one check works with; the `data` of
/// [`converse`] points at it.
struct Talk<'a> {
    /// The answer to every prompt. Without one, a prompt ends the check.
    password: Option<&'a Secret>,
    /// Told what a module has to say to the user. Called on the thread of
    /// the check, from inside libpam: it must not panic.
    say: &'a dyn Fn(&str),
    /// Set when a module asked for something there was no answer to.
    unanswered: Cell<bool>,
}

/// The conversation of a check: every prompt is answered with the password
/// of the [`Talk`] `data` points at, like the other screen lockers do;
/// anything else a module has to say goes to the log and to the talk.
extern "C" fn converse(
    count: c_int,
    messages: *mut *const Message,
    responses: *mut *mut Response,
    data: *mut c_void,
) -> c_int {
    let valid = (1..=PAM_MAX_NUM_MSG).contains(&count);

    if !valid || messages.is_null() || responses.is_null() || data.is_null() {
        return PAM_CONV_ERR;
    }

    let count = count as usize;

    // SAFETY: PAM passes `count` pointers to messages that are valid for
    // the duration of the call, and `data` is the `Talk` given to
    // pam_start(), which outlives the PAM transaction, as does the
    // NUL-terminated password it borrows. The answers are allocated with
    // calloc() and strdup() because PAM frees them with free(); calloc()
    // leaves the answers to the other messages null, as PAM expects.
    unsafe {
        let talk = &*(data as *const Talk);

        let prompted = (0..count).any(|i| {
            let message = *messages.add(i);
            !message.is_null()
                && matches!((*message).style, PAM_PROMPT_ECHO_OFF | PAM_PROMPT_ECHO_ON)
        });

        // Nothing to answer with: the conversation fails, rather than hand
        // the module an empty answer to take for a wrong password.
        if prompted && talk.password.is_none() {
            talk.unanswered.set(true);
            return PAM_CONV_ERR;
        }

        let answers = libc::calloc(count, std::mem::size_of::<Response>()) as *mut Response;

        if answers.is_null() {
            return PAM_BUF_ERR;
        }

        for i in 0..count {
            let message = *messages.add(i);

            if message.is_null() {
                continue;
            }

            match ((*message).style, talk.password) {
                // A failed strdup() leaves the answer null, which the
                // module takes as no password: the attempt fails.
                (PAM_PROMPT_ECHO_OFF | PAM_PROMPT_ECHO_ON, Some(password)) => {
                    (*answers.add(i)).text = libc::strdup(password.0.as_ptr() as *const c_char);
                }
                _ if !(*message).text.is_null() => {
                    let text = CStr::from_ptr((*message).text).to_string_lossy();
                    log::info!("pam: {text}");
                    (talk.say)(&text);
                }
                _ => {}
            }
        }

        *responses = answers;
    }

    PAM_SUCCESS
}

/// Run one PAM transaction: whether `user` is who they say, by the rules of
/// `service`. An `Err` carries PAM's result and what it means in words.
fn authenticate(service: &CStr, user: &CStr, talk: &Talk) -> Result<(), (c_int, String)> {
    let conversation = Conversation {
        converse,
        data: talk as *const Talk as *mut c_void,
    };

    let mut handle: *mut Handle = ptr::null_mut();

    // SAFETY: the names are NUL-terminated, PAM copies the conversation
    // structure, and `handle` is where it stores the new transaction.
    let started = unsafe { pam_start(service.as_ptr(), user.as_ptr(), &conversation, &mut handle) };

    if started != PAM_SUCCESS || handle.is_null() {
        return Err((started, format!("PAM cannot start (error {started})")));
    }

    // SAFETY: `handle` is the transaction pam_start() just made; it is
    // ended exactly once, here. `talk`, which the conversation reads, is
    // borrowed for the whole of it. pam_strerror() returns a static text
    // or null.
    unsafe {
        let result = pam_authenticate(handle, 0);

        let outcome = match result {
            PAM_SUCCESS => {
                // Renew what the login set up from the password (Kerberos
                // tickets and the like). Having nothing to renew is not a
                // reason to stay locked, so the result does not matter.
                pam_setcred(handle, PAM_REFRESH_CRED);

                Ok(())
            }
            other => {
                let text = pam_strerror(handle, other);

                Err(if text.is_null() {
                    (other, format!("PAM error {other}"))
                } else {
                    (other, CStr::from_ptr(text).to_string_lossy().into_owned())
                })
            }
        };

        pam_end(handle, result);
        outcome
    }
}

/// Check `password` for `user` by the rules of `service`. An `Err` carries
/// what to tell the user. This blocks, for seconds after a wrong password
/// (PAM's delay against guessing), so it belongs on a thread of its own.
pub fn check(service: &CStr, user: &CStr, password: &Secret) -> Result<(), String> {
    let talk = Talk {
        password: Some(password),
        say: &|_| {},
        unanswered: Cell::new(false),
    };

    authenticate(service, user, &talk).map_err(|(result, text)| match result {
        PAM_AUTH_ERR => "Wrong password".to_string(),
        _ => text,
    })
}

/// Why a check without typing did not let the user in.
pub enum KeyFailure {
    /// Not this time: no key plugged in, or nobody touched it.
    Refused,
    /// The rules of the service asked for something to be typed, which
    /// they must not: trying again would count as one failed login after
    /// another.
    Prompted,
}

/// Check that `user` is there by the rules of `service`, which ask for
/// nothing to be typed: a security key to touch, say. `say` is told what
/// the module wants of the user, on the calling thread. This blocks for as
/// long as the module waits for the user, so it belongs on a thread of its
/// own.
pub fn check_key(service: &CStr, user: &CStr, say: &dyn Fn(&str)) -> Result<(), KeyFailure> {
    let talk = Talk {
        password: None,
        say,
        unanswered: Cell::new(false),
    };

    authenticate(service, user, &talk).map_err(|(_, text)| {
        if talk.unanswered.get() {
            return KeyFailure::Prompted;
        }

        log::debug!("key check: {text}");
        KeyFailure::Refused
    })
}
