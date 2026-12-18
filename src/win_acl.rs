//! RAII-safe Windows Security Descriptor helpers for Named Pipes and elevated staging folders.
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
use anyhow::{anyhow, bail, Context, Result};
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW,
    EXPLICIT_ACCESS_W, SET_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_USER,
    TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
};
use windows::Win32::Security::{
    AllocateAndInitializeSid, FreeSid, GetTokenInformation, InitializeSecurityDescriptor,
    IsWellKnownSid, SetSecurityDescriptorDacl, TokenUser, WinBuiltinAdministratorsSid,
    WinLocalSystemSid, ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    SECURITY_DESCRIPTOR, SECURITY_NT_AUTHORITY, SUB_CONTAINERS_AND_OBJECTS_INHERIT, TOKEN_QUERY,
    TOKEN_USER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

fn encode_wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

struct OwnedAcl(*mut ACL);

impl Drop for OwnedAcl {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0.cast())));
            }
        }
    }
}

struct OwnedSid(PSID);

impl Drop for OwnedSid {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                FreeSid(self.0);
            }
        }
    }
}

pub struct SecurityDescriptor {
    _sd: Box<SECURITY_DESCRIPTOR>,
    _acl: OwnedAcl,
    _sids: Vec<OwnedSid>,
    _token_buf: Vec<u64>,
    attrs: SECURITY_ATTRIBUTES,
}
impl SecurityDescriptor {
    pub fn as_security_attributes(&self) -> &SECURITY_ATTRIBUTES {
        &self.attrs
    }
}

impl SecurityDescriptor {
    pub fn current_user_sid_string() -> Result<String> {
        let mut token = HANDLE::default();
        unsafe {
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
                .context("OpenProcessToken failed")?;
        }
        let token_buf = (|| -> Result<Vec<u64>> {
            let mut needed = 0u32;
            let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
            if (needed as usize) < size_of::<TOKEN_USER>() {
                bail!("GetTokenInformation(TokenUser) returned invalid length");
            }
            let words = (needed as usize).div_ceil(size_of::<u64>());
            let mut buf = vec![0u64; words];
            unsafe {
                GetTokenInformation(
                    token,
                    TokenUser,
                    Some(buf.as_mut_ptr().cast::<c_void>()),
                    (words * size_of::<u64>()) as u32,
                    &mut needed,
                )
                .context("GetTokenInformation(TokenUser) failed")?;
            }
            Ok(buf)
        })();
        unsafe {
            let _ = CloseHandle(token);
        }
        let token_buf = token_buf?;
        let user_sid = unsafe { (*(token_buf.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        if user_sid.is_invalid() {
            bail!("current process token returned an invalid user SID");
        }

        let mut string_sid = PWSTR::default();
        unsafe {
            ConvertSidToStringSidW(user_sid, &mut string_sid)
                .context("ConvertSidToStringSidW failed")?;
        }
        let sid_ptr = string_sid.0;
        if sid_ptr.is_null() {
            bail!("ConvertSidToStringSidW returned an empty SID");
        }
        let mut len = 0usize;
        unsafe {
            while *sid_ptr.add(len) != 0 {
                len += 1;
            }
        }
        let sid = unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(sid_ptr, len)) };
        unsafe {
            let _ = LocalFree(Some(HLOCAL(sid_ptr.cast())));
        }
        Ok(sid)
    }

    /// Build a DACL granting `access_mask` exclusively to the current process token's user SID.
    pub fn current_user_only(access_mask: u32) -> Result<Self> {
        let mut token = HANDLE::default();
        unsafe {
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
                .context("OpenProcessToken failed")?;
        }
        let token_buf = (|| -> Result<Vec<u64>> {
            let mut needed = 0u32;
            let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
            if (needed as usize) < size_of::<TOKEN_USER>() {
                bail!("GetTokenInformation(TokenUser) returned invalid length");
            }
            let words = (needed as usize).div_ceil(size_of::<u64>());
            let mut buf = vec![0u64; words];
            unsafe {
                GetTokenInformation(
                    token,
                    TokenUser,
                    Some(buf.as_mut_ptr().cast::<c_void>()),
                    (words * size_of::<u64>()) as u32,
                    &mut needed,
                )
                .context("GetTokenInformation(TokenUser) failed")?;
            }
            Ok(buf)
        })();
        unsafe {
            let _ = CloseHandle(token);
        }
        let token_buf = token_buf?;
        let user_sid = unsafe { (*(token_buf.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        if user_sid.is_invalid() {
            bail!("current process token returned an invalid user SID");
        }

        let ea = EXPLICIT_ACCESS_W {
            grfAccessPermissions: access_mask,
            grfAccessMode: SET_ACCESS,
            grfInheritance: NO_INHERITANCE,
            Trustee: TRUSTEE_W {
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: PWSTR(user_sid.0.cast::<u16>()),
                ..Default::default()
            },
        };

        Self::from_entries(&[ea], Vec::new(), token_buf)
    }

    /// Build an inheritable DACL granting `access_mask` only to `BUILTIN\Administrators` and `SYSTEM`.
    pub fn admins_and_system_only(access_mask: u32) -> Result<Self> {
        let mut admin_sid = PSID::default();
        let mut system_sid = PSID::default();
        unsafe {
            // S-1-5-32-544 (BUILTIN\Administrators)
            AllocateAndInitializeSid(
                &SECURITY_NT_AUTHORITY,
                2,
                0x0000_0020,
                0x0000_0220,
                0,
                0,
                0,
                0,
                0,
                0,
                &mut admin_sid,
            )
            .context("AllocateAndInitializeSid(Administrators) failed")?;
        }
        let admin_owned = OwnedSid(admin_sid);

        unsafe {
            // S-1-5-18 (NT AUTHORITY\SYSTEM)
            AllocateAndInitializeSid(
                &SECURITY_NT_AUTHORITY,
                1,
                0x0000_0012,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                &mut system_sid,
            )
            .context("AllocateAndInitializeSid(SYSTEM) failed")?;
        }
        let system_owned = OwnedSid(system_sid);

        let entries = [
            EXPLICIT_ACCESS_W {
                grfAccessPermissions: access_mask,
                grfAccessMode: SET_ACCESS,
                grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
                Trustee: TRUSTEE_W {
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                    ptstrName: PWSTR(admin_owned.0 .0.cast::<u16>()),
                    ..Default::default()
                },
            },
            EXPLICIT_ACCESS_W {
                grfAccessPermissions: access_mask,
                grfAccessMode: SET_ACCESS,
                grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
                Trustee: TRUSTEE_W {
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                    ptstrName: PWSTR(system_owned.0 .0.cast::<u16>()),
                    ..Default::default()
                },
            },
        ];

        Self::from_entries(&entries, vec![admin_owned, system_owned], Vec::new())
    }

    /// Build an inheritable DACL granting full access to Administrators and SYSTEM,
    /// and read access to BUILTIN\Users.
    pub fn admins_system_and_users_read(
        full_access_mask: u32,
        users_read_mask: u32,
    ) -> Result<Self> {
        let mut admin_sid = PSID::default();
        let mut system_sid = PSID::default();
        let mut users_sid = PSID::default();
        unsafe {
            AllocateAndInitializeSid(
                &SECURITY_NT_AUTHORITY,
                2,
                0x0000_0020,
                0x0000_0220,
                0,
                0,
                0,
                0,
                0,
                0,
                &mut admin_sid,
            )
            .context("AllocateAndInitializeSid(Administrators) failed")?;
            AllocateAndInitializeSid(
                &SECURITY_NT_AUTHORITY,
                1,
                0x0000_0012,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                &mut system_sid,
            )
            .context("AllocateAndInitializeSid(SYSTEM) failed")?;
            AllocateAndInitializeSid(
                &SECURITY_NT_AUTHORITY,
                2,
                0x0000_0020,
                0x0000_0221,
                0,
                0,
                0,
                0,
                0,
                0,
                &mut users_sid,
            )
            .context("AllocateAndInitializeSid(Users) failed")?;
        }
        let admin_owned = OwnedSid(admin_sid);
        let system_owned = OwnedSid(system_sid);
        let users_owned = OwnedSid(users_sid);
        let entries = [
            EXPLICIT_ACCESS_W {
                grfAccessPermissions: full_access_mask,
                grfAccessMode: SET_ACCESS,
                grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
                Trustee: TRUSTEE_W {
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                    ptstrName: PWSTR(admin_owned.0 .0.cast::<u16>()),
                    ..Default::default()
                },
            },
            EXPLICIT_ACCESS_W {
                grfAccessPermissions: full_access_mask,
                grfAccessMode: SET_ACCESS,
                grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
                Trustee: TRUSTEE_W {
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                    ptstrName: PWSTR(system_owned.0 .0.cast::<u16>()),
                    ..Default::default()
                },
            },
            EXPLICIT_ACCESS_W {
                grfAccessPermissions: users_read_mask,
                grfAccessMode: SET_ACCESS,
                grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
                Trustee: TRUSTEE_W {
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                    ptstrName: PWSTR(users_owned.0 .0.cast::<u16>()),
                    ..Default::default()
                },
            },
        ];

        Self::from_entries(
            &entries,
            vec![admin_owned, system_owned, users_owned],
            Vec::new(),
        )
    }

    pub fn verify_admins_or_system_owner(path: &Path) -> Result<()> {
        let wide = encode_wide_path(path);
        let mut owner_sid = PSID::default();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let err = unsafe {
            GetNamedSecurityInfoW(
                windows::core::PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(&mut owner_sid),
                None,
                None,
                None,
                &mut sd,
            )
        };
        if err.0 != 0 {
            bail!(
                "GetNamedSecurityInfoW failed for {} ({})",
                path.display(),
                err.0
            );
        }
        let is_trusted_owner = !owner_sid.is_invalid()
            && unsafe {
                IsWellKnownSid(owner_sid, WinBuiltinAdministratorsSid).as_bool()
                    || IsWellKnownSid(owner_sid, WinLocalSystemSid).as_bool()
            };
        if !sd.0.is_null() {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(sd.0)));
            }
        }
        if !is_trusted_owner {
            bail!(
                "untrusted owner on elevated staging directory {}",
                path.display()
            );
        }
        Ok(())
    }

    pub fn set_admins_owner(path: &Path) -> Result<()> {
        let mut admin_sid = PSID::default();
        unsafe {
            AllocateAndInitializeSid(
                &SECURITY_NT_AUTHORITY,
                2,
                0x0000_0020,
                0x0000_0220,
                0,
                0,
                0,
                0,
                0,
                0,
                &mut admin_sid,
            )
            .context("AllocateAndInitializeSid(Administrators) failed")?;
        }
        let admin_owned = OwnedSid(admin_sid);
        let wide = encode_wide_path(path);
        let err = unsafe {
            SetNamedSecurityInfoW(
                windows::core::PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(admin_owned.0),
                None,
                None,
                None,
            )
        };
        if err.0 != 0 {
            bail!(
                "SetNamedSecurityInfoW could not set Administrators as owner of {} ({})",
                path.display(),
                err.0
            );
        }
        Ok(())
    }

    /// Verify that `path` is owned by Administrators or SYSTEM and enforce a protected
    /// DACL granting `access_mask` exclusively to Administrators and SYSTEM.
    pub fn enforce_admins_and_system_dir(path: &Path, access_mask: u32) -> Result<()> {
        Self::verify_admins_or_system_owner(path)?;
        let sd = Self::admins_and_system_only(access_mask)?;
        let wide = encode_wide_path(path);
        let err = unsafe {
            SetNamedSecurityInfoW(
                windows::core::PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(sd._acl.0),
                None,
            )
        };
        if err.0 != 0 {
            bail!(
                "SetNamedSecurityInfoW failed for {} ({})",
                path.display(),
                err.0
            );
        }
        Ok(())
    }

    pub fn enforce_admins_system_and_users_read_dir(
        path: &Path,
        full_access_mask: u32,
        users_read_mask: u32,
    ) -> Result<()> {
        Self::verify_admins_or_system_owner(path)?;
        let sd = Self::admins_system_and_users_read(full_access_mask, users_read_mask)?;
        let wide = encode_wide_path(path);
        let err = unsafe {
            SetNamedSecurityInfoW(
                windows::core::PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(sd._acl.0),
                None,
            )
        };
        if err.0 != 0 {
            bail!(
                "SetNamedSecurityInfoW failed for {} ({})",
                path.display(),
                err.0
            );
        }
        Ok(())
    }

    fn from_entries(
        entries: &[EXPLICIT_ACCESS_W],
        sids: Vec<OwnedSid>,
        token_buf: Vec<u64>,
    ) -> Result<Self> {
        let mut raw_acl: *mut ACL = std::ptr::null_mut();
        let err = unsafe { SetEntriesInAclW(Some(entries), None, &mut raw_acl) };
        if err.0 != 0 || raw_acl.is_null() {
            return Err(anyhow!("SetEntriesInAclW failed ({})", err.0));
        }
        let acl = OwnedAcl(raw_acl);

        let mut sd = Box::new(unsafe { zeroed::<SECURITY_DESCRIPTOR>() });
        let psd = PSECURITY_DESCRIPTOR((&mut *sd as *mut SECURITY_DESCRIPTOR).cast::<c_void>());
        unsafe {
            InitializeSecurityDescriptor(psd, SECURITY_DESCRIPTOR_REVISION)
                .context("InitializeSecurityDescriptor failed")?;
            SetSecurityDescriptorDacl(psd, true, Some(acl.0), false)
                .context("SetSecurityDescriptorDacl failed")?;
        }

        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: psd.0,
            bInheritHandle: BOOL(0),
        };

        Ok(Self {
            _sd: sd,
            _acl: acl,
            _sids: sids,
            _token_buf: token_buf,
            attrs,
        })
    }
}

unsafe impl Send for OwnedAcl {}
unsafe impl Sync for OwnedAcl {}
unsafe impl Send for SecurityDescriptor {}
unsafe impl Sync for SecurityDescriptor {}
