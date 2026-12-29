//! Which children started under a token of their own join the session (ADR-3, ADR-40).
//!
//! `CreateProcessAsUser` starts two kinds of children. A server hands its worker its own account with rights
//! taken out, and the worker is one more process of that server. A sandbox hands out a token that is locked
//! in, sets the child up before it first runs, and counts on nobody else being inside it. The first kind
//! follows the session like any other child. The second is left as it was: seen, and named in the report as
//! a process on the real clock.
//!
//! The two are told apart by what the token says and not by who starts it. Any answer that is missing counts
//! as the second kind.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::core::s;
use windows::Win32::Foundation::{HANDLE, HMODULE};
use windows::Win32::Security::{
    TokenIntegrityLevel, TokenIsAppContainer, TokenRestrictedSids, TokenUser, SID_AND_ATTRIBUTES, TOKEN_GROUPS,
    TOKEN_INFORMATION_CLASS,
};
use windows::Win32::System::LibraryLoader::GetProcAddress;
use windows::Win32::System::Threading::EXTENDED_STARTUPINFO_PRESENT;

/// `GetTokenInformation`, from kernelbase. Imported by name it would come from advapi32, which a target may
/// not have loaded and would get with the hook.
type AskFn = unsafe extern "system" fn(HANDLE, TOKEN_INFORMATION_CLASS, *mut c_void, u32, *mut u32) -> i32;
static ASK: OnceLock<AskFn> = OnceLock::new();

/// The token of this process, open for a query: `GetCurrentProcessToken` of the Windows headers.
const OWN: HANDLE = HANDLE(-4isize as *mut c_void);

/// `SE_GROUP_USE_FOR_DENY_ONLY`: the identifier counts where something is refused and opens nothing.
const DENY_ONLY: u32 = 0x10;

/// Words of the longest identifier: 8 bytes in front and fifteen parts of 4.
const SID_WORDS: usize = 17;

/// Find the call the questions go through. Without it no child under a token of its own is followed.
///
/// # Safety
/// `kernelbase` must be the module of that name.
pub(crate) unsafe fn find(kernelbase: HMODULE) { unsafe {
    if let Some(ask) = GetProcAddress(kernelbase, s!("GetTokenInformation")) {
        let _ = ASK.set(core::mem::transmute::<unsafe extern "system" fn() -> isize, AskFn>(ask));
    }
}}

/// Whether a child started under `token` with these creation flags is one the session follows.
///
/// # Safety
/// `token` must be null or a handle the caller may use.
pub(crate) unsafe fn follows(token: HANDLE, flags: u32) -> bool { unsafe {
    if token.0.is_null() {
        return true;
    }
    // Attributes beside the start carry what a sandbox sets up: a list of handles, a policy that refuses
    // libraries Microsoft did not sign, the container itself.
    if flags & EXTENDED_STARTUPINFO_PRESENT.0 != 0 {
        return false;
    }
    // The session's objects are open to this account by name, so the child must be this account, and able to
    // use it: a token can carry its own user as one that only refuses.
    let account = named(token, TokenUser);
    account.is_some_and(|account| account.attributes & DENY_ONLY == 0)
        && account.map(|a| a.sid) == named(OWN, TokenUser).map(|a| a.sid)
        && same_level(token)
        && restricting_accounts(token) == Some(0)
        && number(token, TokenIsAppContainer) == Some(0)
}}

/// An identifier a token names something by, as the words it is made of, and what stands beside it.
#[derive(Clone, Copy)]
struct Named {
    sid: [u32; SID_WORDS],
    attributes: u32,
}

/// Room for the answers: the longest is an identifier with a pointer to it and its attributes in front.
/// Aligned for that pointer.
#[repr(C, align(8))]
struct Room([u32; SID_WORDS + 7]);

impl Room {
    fn new() -> Room {
        Room([0; SID_WORDS + 7])
    }

    /// What the token says to one question, or `None` when it does not say, or says more than fits.
    ///
    /// An answer points at its own parts, so it is read in the room it was written to and never handed on by
    /// value: the copy would point at the room it came from.
    unsafe fn answer(&mut self, token: HANDLE, what: TOKEN_INFORMATION_CLASS) -> Option<&Room> { unsafe {
        let ask = ASK.get()?;
        let mut size = 0u32;
        let said = ask(token, what, self.0.as_mut_ptr().cast(), size_of::<Room>() as u32, &mut size);
        (said != 0).then_some(&*self)
    }}

    /// The words of the identifier at `at`, which has to be in this room.
    fn identifier(&self, at: *const c_void) -> Option<[u32; SID_WORDS]> {
        let bytes = (at as usize).checked_sub(self.0.as_ptr() as usize)?;
        let words = self.0.get(bytes / 4..).filter(|_| bytes.is_multiple_of(4))?;
        // Its second byte says how many parts stand after the first two words.
        let [_, parts, _, _] = words.first()?.to_le_bytes();
        let words = words.get(..2 + usize::from(parts))?;
        let mut sid = [0; SID_WORDS];
        sid.get_mut(..words.len())?.copy_from_slice(words);
        Some(sid)
    }
}

/// The one identifier an answer holds. `what` must be a class whose answer is one.
unsafe fn named(token: HANDLE, what: TOKEN_INFORMATION_CLASS) -> Option<Named> { unsafe {
    let mut room = Room::new();
    let answer = room.answer(token, what)?;
    let one = &*answer.0.as_ptr().cast::<SID_AND_ATTRIBUTES>();
    Some(Named { sid: answer.identifier(one.Sid.0)?, attributes: one.Attributes })
}}

/// Whether Windows trusts the token as much as this process. The level is an identifier of its own.
unsafe fn same_level(token: HANDLE) -> bool { unsafe {
    let level = named(token, TokenIntegrityLevel).map(|level| level.sid);
    level.is_some() && level == named(OWN, TokenIntegrityLevel).map(|level| level.sid)
}}

/// How many accounts the token is locked in to: everything it opens has to be open to one of them as well.
/// `None` also when they are too many to be read, which is some.
unsafe fn restricting_accounts(token: HANDLE) -> Option<u32> { unsafe {
    let mut room = Room::new();
    let answer = room.answer(token, TokenRestrictedSids)?;
    Some((*answer.0.as_ptr().cast::<TOKEN_GROUPS>()).GroupCount)
}}

/// An answer that is one number.
unsafe fn number(token: HANDLE, what: TOKEN_INFORMATION_CLASS) -> Option<u32> { unsafe {
    Room::new().answer(token, what).map(|answer| answer.0[0])
}}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::Security::{
        CreateRestrictedToken, CreateWellKnownSid, DuplicateTokenEx, EqualSid, SecurityImpersonation, SetTokenInformation,
        TokenPrimary, WinBuiltinAdministratorsSid, WinLowLabelSid, WinWorldSid, CREATE_RESTRICTED_TOKEN_FLAGS,
        DISABLE_MAX_PRIVILEGE, PSID, TOKEN_ALL_ACCESS, TOKEN_MANDATORY_LABEL, WELL_KNOWN_SID_TYPE,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleA;
    use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcess, OpenProcessToken, CREATE_SUSPENDED};

    fn raw(handle: &OwnedHandle) -> HANDLE {
        HANDLE(handle.as_raw_handle())
    }

    /// The token of this test, open for making others of it.
    fn own() -> OwnedHandle {
        let mut token = HANDLE::default();
        // SAFETY: the pseudo-handle of this process, and the handle is taken over once.
        unsafe {
            find(GetModuleHandleA(s!("kernelbase.dll")).expect("kernelbase"));
            OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token).expect("the token of this process");
            OwnedHandle::from_raw_handle(token.0)
        }
    }

    fn copy(of: &OwnedHandle) -> OwnedHandle {
        let mut token = HANDLE::default();
        // SAFETY: an open token, and the handle is taken over once.
        unsafe {
            DuplicateTokenEx(raw(of), TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut token)
                .expect("a copy of the token");
            OwnedHandle::from_raw_handle(token.0)
        }
    }

    /// An identifier Windows knows by name, in room of its own.
    struct Known([u32; SID_WORDS]);

    impl Known {
        fn new(what: WELL_KNOWN_SID_TYPE) -> Known {
            let mut sid = Known([0; SID_WORDS]);
            let mut size = size_of_val(&sid.0) as u32;
            // SAFETY: room for the longest identifier.
            unsafe { CreateWellKnownSid(what, None, Some(sid.psid()), &mut size) }.expect("a well-known identifier");
            sid
        }

        fn psid(&mut self) -> PSID {
            PSID(self.0.as_mut_ptr().cast())
        }

        fn entry(&mut self) -> SID_AND_ATTRIBUTES {
            SID_AND_ATTRIBUTES { Sid: self.psid(), Attributes: 0 }
        }
    }

    /// A token made of `of` with these groups turned to refusing only, and locked in to these.
    fn less(
        of: &OwnedHandle,
        flags: CREATE_RESTRICTED_TOKEN_FLAGS,
        refusing: &[SID_AND_ATTRIBUTES],
        locked_in_to: &[SID_AND_ATTRIBUTES],
    ) -> OwnedHandle {
        let some = |list: &'_ [SID_AND_ATTRIBUTES]| (!list.is_empty()).then(|| list.to_vec());
        let mut token = HANDLE::default();
        // SAFETY: an open token, identifiers that outlive the call, and the handle is taken over once.
        unsafe {
            CreateRestrictedToken(
                raw(of), flags, some(refusing).as_deref(), None, some(locked_in_to).as_deref(), &mut token,
            )
            .expect("a token with less");
            OwnedHandle::from_raw_handle(token.0)
        }
    }

    fn joins(token: &OwnedHandle) -> bool {
        // SAFETY: an open token.
        unsafe { follows(raw(token), CREATE_SUSPENDED.0) }
    }

    /// A child without a token of its own, under a copy of this one, and under this one with the rights and the
    /// administrators taken out, the way a database server starts its workers.
    #[test]
    fn a_child_of_the_same_account_joins_with_fewer_rights_too() {
        let own = own();
        // SAFETY: no token at all.
        assert!(unsafe { follows(HANDLE::default(), 0) }, "no token");
        assert!(joins(&own), "this very token");
        assert!(joins(&copy(&own)), "a copy of it");
        let mut administrators = Known::new(WinBuiltinAdministratorsSid);
        assert!(joins(&less(&own, DISABLE_MAX_PRIVILEGE, &[administrators.entry()], &[])), "fewer rights");
    }

    /// What a sandbox makes of a token: locked in to a list of accounts, trusted less, its user one that only
    /// refuses. A start with attributes beside it is left alone under any token.
    #[test]
    fn a_child_a_sandbox_set_up_does_not_join() {
        let own = own();
        let none = CREATE_RESTRICTED_TOKEN_FLAGS(0);
        let mut everyone = Known::new(WinWorldSid);
        assert!(!joins(&less(&own, none, &[], &[everyone.entry()])), "locked in");

        // SAFETY: an open token, and the identifier outlives the call.
        let mut user = unsafe { named(raw(&own), TokenUser) }.expect("the user of this test").sid;
        let entry = SID_AND_ATTRIBUTES { Sid: PSID(user.as_mut_ptr().cast()), Attributes: 0 };
        assert!(!joins(&less(&own, none, &[entry], &[])), "a user that only refuses");

        let low = copy(&own);
        let mut level = Known::new(WinLowLabelSid);
        let label = TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: level.psid(), Attributes: 0x20 } };
        let size = (size_of::<TOKEN_MANDATORY_LABEL>() + size_of_val(&level.0)) as u32;
        // SAFETY: a token of the test's own, and a label that outlives the call.
        unsafe { SetTokenInformation(raw(&low), TokenIntegrityLevel, (&raw const label).cast(), size) }.expect("a lower level");
        assert!(!joins(&low), "trusted less");

        // SAFETY: an open token.
        assert!(!unsafe { follows(raw(&own), EXTENDED_STARTUPINFO_PRESENT.0) }, "attributes beside the start");
    }

    /// The identifier is the one Windows itself reads from the token, and one that is not in the room of its
    /// answer is not read at all: an answer copied to another room still points at the old one.
    #[test]
    fn an_identifier_is_read_only_from_the_room_of_its_answer() {
        let own = own();
        let mut room = Room::new();
        // SAFETY: an open token, and a room that outlives what is read of it.
        unsafe {
            let answer = room.answer(raw(&own), TokenUser).expect("the user of this test");
            let at = (*answer.0.as_ptr().cast::<SID_AND_ATTRIBUTES>()).Sid;
            let mut read = answer.identifier(at.0).expect("an identifier in the room");
            EqualSid(at, PSID(read.as_mut_ptr().cast())).expect("the very identifier");
            assert_eq!(named(raw(&own), TokenUser).map(|user| user.sid), Some(read));

            let elsewhere = Room(answer.0);
            assert_eq!(elsewhere.identifier(at.0), None, "an answer that was moved");
            assert_eq!(answer.identifier(std::ptr::null()), None, "no identifier");
            assert_eq!(answer.identifier(at.0.byte_add(1)), None, "between two words");
        }
    }

    /// A handle that answers no question about a token is no reason to go into its child.
    #[test]
    fn a_handle_that_is_no_token_does_not_join() {
        let _own = own();
        // SAFETY: an event of the test's own, and the handle is taken over once.
        let event = unsafe { OwnedHandle::from_raw_handle(CreateEventW(None, false, false, None).expect("an event").0) };
        assert!(!joins(&event));
    }
}
