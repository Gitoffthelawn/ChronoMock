//! Whose account a process runs under, and letting that account onto the clock of a session (ADR-40).
//!
//! A program the session starts runs under the core's own account, and everything the core makes is open to
//! it. A process that was running already, or a Windows service, can run under another one, and then has to be
//! let in by name: to the control block, to the events that announce a change of the clock, and to the core
//! itself, which its hook watches to learn that the session is over (ADR-14).

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::{
    GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_NOT_ALL_ASSIGNED, ERROR_SUCCESS, HANDLE, HLOCAL, LUID,
};
use windows::Win32::Security::Authorization::{
    GetSecurityInfo, SetEntriesInAclW, SetSecurityInfo, EXPLICIT_ACCESS_W, GRANT_ACCESS, SE_KERNEL_OBJECT, TRUSTEE_IS_SID,
    TRUSTEE_W,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, GetLengthSid, GetTokenInformation, LookupPrivilegeValueW, TokenIsAppContainer, TokenSessionId,
    TokenUser, ACL, DACL_SECURITY_INFORMATION, LUID_AND_ATTRIBUTES, NO_INHERITANCE, PSECURITY_DESCRIPTOR, PSID,
    SE_DEBUG_NAME, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_INFORMATION_CLASS, TOKEN_PRIVILEGES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_ACCESS_RIGHTS};
use windows::core::{PCWSTR, PWSTR};

use crate::failure::win32_detail;

/// An account, by the identifier Windows knows it by. Held as whole words, which is the alignment one needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Account(Vec<u32>);

impl Account {
    /// # Safety
    /// `sid` must point to a valid identifier.
    unsafe fn copied_from(sid: PSID) -> Account { unsafe {
        let words = (GetLengthSid(sid) as usize).div_ceil(size_of::<u32>());
        Account(std::slice::from_raw_parts(sid.0.cast::<u32>(), words).to_vec())
    }}

    pub(crate) fn sid(&self) -> PSID {
        PSID(self.0.as_ptr().cast_mut().cast())
    }
}

/// What a process's token says about where it can reach.
#[derive(Debug)]
pub(crate) struct RunsAs {
    pub(crate) account: Account,
    /// It is an application from the Store, or another one Windows keeps in a container, which sees none of
    /// the names a session stands under.
    pub(crate) packaged: bool,
    /// The Windows session it runs in: 0 for services, one for each person signed in.
    pub(crate) windows_session: u32,
}

impl RunsAs {
    /// # Safety
    /// `process` must be an open process handle with at least limited query access, or the pseudo-handle of
    /// this process.
    pub(crate) unsafe fn of(process: HANDLE) -> Result<RunsAs, String> { unsafe {
        let token = token_of(process, TOKEN_QUERY.0)?;
        Ok(RunsAs {
            account: account_of(raw(&token))?,
            packaged: token_number(raw(&token), TokenIsAppContainer)? != 0,
            windows_session: token_number(raw(&token), TokenSessionId)?,
        })
    }}
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// # Safety
/// As [`RunsAs::of`].
unsafe fn token_of(process: HANDLE, access: u32) -> Result<OwnedHandle, String> { unsafe {
    let mut token = HANDLE::default();
    OpenProcessToken(process, windows::Win32::Security::TOKEN_ACCESS_MASK(access), &mut token)
        .map_err(|e| win32_detail("OpenProcessToken", &e))?;
    Ok(OwnedHandle::from_raw_handle(token.0))
}}

/// # Safety
/// `token` must be open for a query.
unsafe fn account_of(token: HANDLE) -> Result<Account, String> { unsafe {
    let mut size = 0u32;
    // Asked for its size first. This call fails by design and only the size it gives is read.
    let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
    // Words of 8 bytes: the answer starts with a pointer.
    let mut answer = vec![0u64; (size as usize).div_ceil(8).max(size_of::<TOKEN_USER>().div_ceil(8))];
    let room = (answer.len() * 8) as u32;
    GetTokenInformation(token, TokenUser, Some(answer.as_mut_ptr().cast()), room, &mut size)
        .map_err(|e| win32_detail("GetTokenInformation", &e))?;
    Ok(Account::copied_from((*answer.as_ptr().cast::<TOKEN_USER>()).User.Sid))
}}

/// One of the answers that are a number.
///
/// # Safety
/// `token` must be open for a query, and `what` a class whose answer is one `u32`.
unsafe fn token_number(token: HANDLE, what: TOKEN_INFORMATION_CLASS) -> Result<u32, String> { unsafe {
    let mut number = 0u32;
    let mut size = 0u32;
    GetTokenInformation(token, what, Some((&raw mut number).cast::<c_void>()), size_of::<u32>() as u32, &mut size)
        .map_err(|e| win32_detail("GetTokenInformation", &e))?;
    Ok(number)
}}

/// Give `account` the rights `rights` to a kernel object of this process, beside everybody who has some
/// already. The object lets everybody in when it has no list at all, and is then left as it is: a list with
/// one name on it would shut the others out.
///
/// # Safety
/// `object` must be an open handle that may read and write the object's access list, or the pseudo-handle of
/// this process.
pub(crate) unsafe fn let_in(object: HANDLE, account: &Account, rights: u32) -> Result<(), String> { unsafe {
    let failed = |operation, code: windows::Win32::Foundation::WIN32_ERROR| {
        Err(win32_detail(operation, &windows::core::Error::from_hresult(code.to_hresult())))
    };
    let mut list: *mut ACL = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let read = GetSecurityInfo(
        object,
        SE_KERNEL_OBJECT,
        DACL_SECURITY_INFORMATION,
        None,
        None,
        Some(&mut list),
        None,
        Some(&mut descriptor),
    );
    if read != ERROR_SUCCESS {
        return failed("GetSecurityInfo", read);
    }
    let _descriptor = Local(descriptor.0);
    if list.is_null() {
        return Ok(());
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: rights,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W { TrusteeForm: TRUSTEE_IS_SID, ptstrName: PWSTR(account.sid().0.cast()), ..Default::default() },
    };
    let mut longer: *mut ACL = std::ptr::null_mut();
    let made = SetEntriesInAclW(Some(&[entry]), Some(list), &mut longer);
    if made != ERROR_SUCCESS {
        return failed("SetEntriesInAclW", made);
    }
    let _longer = Local(longer.cast());
    let set = SetSecurityInfo(object, SE_KERNEL_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(longer), None);
    if set != ERROR_SUCCESS {
        return failed("SetSecurityInfo", set);
    }
    Ok(())
}}

/// Memory Windows handed over, which is given back when this goes.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: allocated by the call that handed it over, and freed here alone.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0)));
        }
    }
}

/// A process opened with `rights`, whoever it runs as. An administrator's right to open processes of other
/// accounts is switched on only when the ordinary way is refused, and off again right after.
///
/// A service runs under an account of its own as a rule, and an administrator without that right may not even
/// ask such a process when it was created. So every question about one goes through here.
///
/// # Safety
/// Always sound: the handle is owned by what comes back.
pub(crate) unsafe fn open_process(pid: u32, rights: PROCESS_ACCESS_RIGHTS) -> windows::core::Result<OwnedHandle> { unsafe {
    let open = || OpenProcess(rights, false, pid).map(|handle| OwnedHandle::from_raw_handle(handle.0));
    open().or_else(|why| {
        if why.code() != ERROR_ACCESS_DENIED.to_hresult() {
            return Err(why);
        }
        let Some(_right) = DebugRight::switched_on() else { return Err(why) };
        open()
    })
}}

/// The right of an administrator to open processes of other accounts, switched on for as long as this
/// lives. A program started meanwhile would inherit it switched on, so it is held around the open and no
/// longer.
pub(crate) struct DebugRight {
    token: OwnedHandle,
    right: LUID,
}

impl DebugRight {
    /// `None` when this process is not an administrator's, which has no such right to switch on, or has it
    /// switched on already, and then it is not this value's to switch off.
    pub(crate) fn switched_on() -> Option<DebugRight> {
        let (token, right) = own_debug_right()?;
        // SAFETY: the token was opened for both.
        let was_off = unsafe { set_right(raw(&token), right, true) }?;
        // Made only when it is to be given back: one that is made and thrown away switches the right off.
        was_off.then(|| DebugRight { token, right })
    }
}

/// This process's token, open for changing its rights, and the number the right goes by.
fn own_debug_right() -> Option<(OwnedHandle, LUID)> {
    let mut right = LUID::default();
    // SAFETY: the pseudo-handle of this process, and a structure that outlives the call.
    unsafe {
        let token = token_of(GetCurrentProcess(), TOKEN_QUERY.0 | TOKEN_ADJUST_PRIVILEGES.0).ok()?;
        LookupPrivilegeValueW(PCWSTR::null(), SE_DEBUG_NAME, &mut right).ok()?;
        Some((token, right))
    }
}

impl Drop for DebugRight {
    fn drop(&mut self) {
        // SAFETY: this process's own token, held open by this value.
        unsafe {
            let _ = set_right(raw(&self.token), self.right, false);
        }
    }
}

/// Switch one right of a token on or off, and say whether that changed it. `None` when the token does not
/// have it.
///
/// # Safety
/// `token` must be open for a query and for a change of its rights.
unsafe fn set_right(token: HANDLE, right: LUID, on: bool) -> Option<bool> { unsafe {
    let attributes = if on { SE_PRIVILEGE_ENABLED } else { Default::default() };
    let wanted = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: right, Attributes: attributes }] };
    let mut before = TOKEN_PRIVILEGES::default();
    let mut size = 0u32;
    AdjustTokenPrivileges(token, false, Some(&wanted), size_of::<TOKEN_PRIVILEGES>() as u32, Some(&mut before), Some(&mut size))
        .ok()?;
    // It succeeds without doing anything when the token lacks the right, and says so here alone. What it
    // changed is what it hands back: nothing, when the right stood that way already.
    (GetLastError() != ERROR_NOT_ALL_ASSIGNED).then_some(before.PrivilegeCount != 0)
}}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Security::Authorization::ConvertStringSidToSidW;
    use windows::Win32::System::Threading::CreateEventW;
    use windows::core::w;

    /// The account every network service runs under, which this test never is.
    fn network_service() -> Account {
        let mut sid = PSID::default();
        // SAFETY: a well-known identifier as text, and the memory it comes back in is freed.
        unsafe {
            ConvertStringSidToSidW(w!("S-1-5-20"), &mut sid).expect("a well-known account");
            let _freed = Local(sid.0);
            Account::copied_from(sid)
        }
    }

    /// The access list of an object, as its bytes, or `None` for one without a list.
    fn list_of(object: HANDLE) -> Option<Vec<u8>> {
        let mut list: *mut ACL = std::ptr::null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: an object of the test's own, and the list is read before its descriptor is freed.
        unsafe {
            let read = GetSecurityInfo(
                object,
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut list),
                None,
                Some(&mut descriptor),
            );
            assert_eq!(read, ERROR_SUCCESS);
            let _descriptor = Local(descriptor.0);
            (!list.is_null()).then(|| std::slice::from_raw_parts(list.cast::<u8>(), usize::from((*list).AclSize)).to_vec())
        }
    }

    /// An account let in stands on the object's list beside the ones that were there, and once however many
    /// times it is let in.
    #[test]
    fn an_account_let_in_joins_the_ones_on_the_list() {
        const SYNCHRONIZE: u32 = 0x0010_0000;
        let account = network_service();
        let bytes: Vec<u8> = account.0.iter().flat_map(|word| word.to_le_bytes()).collect();
        let named = |list: &[u8]| list.windows(bytes.len()).filter(|at| *at == bytes).count();
        // Windows gives a list to an object that has a name, as everything a session makes has.
        let name = crate::launch::to_wide(&format!(r"Local\ChronoAccessTest{}", std::process::id()));
        // SAFETY: an event of this test's own, closed at the end.
        unsafe {
            let event = CreateEventW(None, true, false, PCWSTR(name.as_ptr())).expect("an event");
            let list = || list_of(event).expect("an object with a name has a list");
            let before = list();
            assert_eq!(named(&before), 0, "the canary: the account is not on the list yet");
            let_in(event, &account, SYNCHRONIZE).expect("let in");
            let after = list();
            assert_eq!(named(&after), 1);
            assert!(after.len() > before.len(), "the others were taken off the list");
            let_in(event, &account, SYNCHRONIZE).expect("let in again");
            assert_eq!(list().len(), after.len(), "the list grows with every process of one account");
            let _ = CloseHandle(event);
        }
    }

    /// An object without a list lets everybody in, and one with a single name on its list would not.
    #[test]
    fn an_object_open_to_everybody_stays_open_to_everybody() {
        // SAFETY: an event of this test's own, closed at the end.
        unsafe {
            let event = CreateEventW(None, true, false, PCWSTR::null()).expect("an event");
            assert_eq!(list_of(event), None, "the canary: an object without a name has no list");
            let_in(event, &network_service(), 0x0010_0000).expect("nothing to do");
            assert_eq!(list_of(event), None);
            let _ = CloseHandle(event);
        }
    }

    #[test]
    fn a_process_says_whose_it_is() {
        // SAFETY: the pseudo-handle of this process.
        let me = unsafe { RunsAs::of(GetCurrentProcess()) }.expect("this process's own token");
        assert!(!me.packaged);
        assert_ne!(me.account, network_service());
    }

    /// The right to open other accounts' processes is off again once the value that switched it on is gone.
    #[test]
    fn the_right_to_open_other_accounts_processes_is_given_back() {
        let (token, right) = own_debug_right().expect("this process's own token");
        // Whoever started the tests may have it on, and it is inherited so.
        // SAFETY: the token was opened for both.
        let _ = unsafe { set_right(raw(&token), right, false) };
        let Some(first) = DebugRight::switched_on() else {
            return; // Not an administrator.
        };
        for _ in 0..2 {
            assert!(DebugRight::switched_on().is_none(), "it is on, and asking again must not switch it off");
        }
        drop(first);
        // Another test of this process may hold it for a moment.
        let off_again = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            DebugRight::switched_on().is_some()
        });
        assert!(off_again, "it stayed on");
    }
}
