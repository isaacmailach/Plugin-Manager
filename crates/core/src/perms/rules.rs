//! The reasoning about permissions, kept apart from Windows calls so it can be tested
//! anywhere. Accounts are identified by SID, because names are translated:
//! "Users" is "Benutzer" on a German PC.

pub const EVERYONE: &str = "S-1-1-0";
pub const AUTHENTICATED: &str = "S-1-5-11";
pub const INTERACTIVE: &str = "S-1-5-4";
pub const USERS: &str = "S-1-5-32-545";
/// Groups that include every normal account.
const BROAD: [&str; 4] = [EVERYONE, AUTHENTICATED, INTERACTIVE, USERS];

pub const OBJECT_INHERIT: u8 = 0x01;
pub const CONTAINER_INHERIT: u8 = 0x02;
const NO_PROPAGATE: u8 = 0x04;
const INHERIT_ONLY: u8 = 0x08;
pub const INHERITED: u8 = 0x10;

const READ: u32 = 0x0012_0089;
const WRITE: u32 = 0x0012_0116;
const EXECUTE: u32 = 0x0012_00A0;
const ALL: u32 = 0x001F_01FF;
pub const READ_EXECUTE: u32 = READ | EXECUTE;
/// Add or change files, delete, or change permissions or owner.
const TAMPER: u32 = 0x0002 | 0x0004 | 0x0040 | 0x0001_0000 | 0x0004_0000 | 0x0008_0000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ace {
    pub allow: bool,
    pub flags: u8,
    pub mask: u32,
    pub sid: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Acl {
    /// True when inheritance is turned off.
    pub protected: bool,
    pub aces: Vec<Ace>,
}

impl Ace {
    fn is(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }
    fn broad(&self) -> bool {
        BROAD.contains(&self.sid.as_str())
    }
    /// Expands shorthand rights such as "generic read".
    fn rights(&self) -> u32 {
        let mut m = self.mask & 0x01FF_FFFF;
        for (bit, full) in [(1 << 31, READ), (1 << 30, WRITE), (1 << 29, EXECUTE), (1 << 28, ALL)] {
            if self.mask & bit != 0 {
                m |= full;
            }
        }
        m
    }
}

/// What an ordinary account may do, given entries that pass `applies`.
fn everyones_rights(acl: &Acl, applies: impl Fn(&Ace) -> bool) -> u32 {
    let (mut allowed, mut denied) = (0, 0);
    for ace in acl.aces.iter().filter(|a| a.broad() && applies(a)) {
        if ace.allow {
            allowed |= ace.rights() & !denied;
        } else {
            denied |= ace.rights() & !allowed;
        }
    }
    allowed
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    /// Ordinary accounts can't use it.
    Locked,
    /// Someone is explicitly refused.
    Denied,
    /// Usable, but no longer follows its folder.
    Custom,
}

/// `runs` is true for folders and plugin code, which need more than read access.
pub fn judge(acl: &Acl, runs: bool) -> Verdict {
    let needed = if runs { READ_EXECUTE } else { READ };
    if everyones_rights(acl, |a| !a.is(INHERIT_ONLY)) & needed != needed {
        return Verdict::Locked;
    }
    let refused = |a: &Ace| !a.allow && !a.is(INHERIT_ONLY) && a.rights() & needed != 0;
    if acl.aces.iter().any(refused) {
        return Verdict::Denied;
    }
    if acl.protected { Verdict::Custom } else { Verdict::Ok }
}

/// True if plugins placed in this folder would be usable by every account.
pub fn passes_on_read(acl: &Acl) -> bool {
    [OBJECT_INHERIT, CONTAINER_INHERIT].iter().all(|kind| {
        everyones_rights(acl, |a| a.is(*kind) && !a.is(NO_PROPAGATE)) & READ_EXECUTE == READ_EXECUTE
    })
}

fn lets_everyone_tamper(ace: &Ace) -> bool {
    ace.allow && ace.broad() && ace.rights() & TAMPER != 0
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct FolderVerdict {
    /// Groups that can change plugins without approval.
    pub open_to: Vec<String>,
    /// Ordinary accounts can't use the folder, or what's put in it.
    pub blocks_users: bool,
    /// The excess access comes from a parent folder.
    pub from_parent: bool,
}

pub fn judge_folder(acl: &Acl) -> FolderVerdict {
    let mut v = FolderVerdict {
        blocks_users: judge(acl, true) == Verdict::Locked || !passes_on_read(acl),
        ..Default::default()
    };
    for ace in acl.aces.iter().filter(|a| lets_everyone_tamper(a)) {
        if !v.open_to.contains(&ace.sid) {
            v.open_to.push(ace.sid.clone());
        }
        v.from_parent |= ace.is(INHERITED);
    }
    v
}

/// The folder's own entries after repair: write access for everyone goes, read access stays.
pub fn repaired_folder(acl: &Acl) -> Acl {
    let mut fixed = Acl {
        protected: acl.protected,
        aces: acl.aces.iter().filter(|a| a.is(INHERITED) || !lets_everyone_tamper(a)).cloned().collect(),
    };
    if judge(&fixed, true) == Verdict::Locked || !passes_on_read(&fixed) {
        fixed.aces.push(Ace {
            allow: true,
            flags: OBJECT_INHERIT | CONTAINER_INHERIT,
            mask: READ_EXECUTE,
            sid: USERS.into(),
        });
    }
    fixed
}

/// Writes an ACL as SDDL. Inherited entries are left out: Windows works those out again
/// from the parent folder.
pub fn to_sddl(acl: &Acl) -> String {
    let mut s = String::from(if acl.protected { "D:P" } else { "D:" });
    for ace in acl.aces.iter().filter(|a| !a.is(INHERITED)) {
        let mut flags = String::new();
        for (bit, text) in [
            (OBJECT_INHERIT, "OI"),
            (CONTAINER_INHERIT, "CI"),
            (NO_PROPAGATE, "NP"),
            (INHERIT_ONLY, "IO"),
        ] {
            if ace.is(bit) {
                flags.push_str(text);
            }
        }
        let kind = if ace.allow { "A" } else { "D" };
        s.push_str(&format!("({kind};{flags};0x{:x};;;{})", ace.mask, ace.sid));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const OICI: u8 = OBJECT_INHERIT | CONTAINER_INHERIT;
    fn allow(flags: u8, mask: u32, sid: &str) -> Ace {
        Ace { allow: true, flags, mask, sid: sid.into() }
    }

    /// The real UAD plugin this feature was designed around.
    fn uad_plugin() -> Acl {
        Acl {
            protected: true,
            aces: vec![
                allow(OICI, ALL, "S-1-5-18"),
                allow(OICI, ALL, "S-1-5-32-544"),
                allow(OICI, ALL, "S-1-5-21-1-2-3-1001"),
            ],
        }
    }

    /// The VST3 folder from the same PC.
    fn vst3_folder() -> Acl {
        Acl {
            protected: false,
            aces: vec![
                allow(OICI, ALL, EVERYONE),
                allow(INHERITED, ALL, "S-1-5-32-544"),
                allow(INHERITED, READ_EXECUTE, USERS),
                allow(INHERITED | OICI | INHERIT_ONLY, 0xA000_0000, USERS),
            ],
        }
    }

    #[test]
    fn the_uad_plugin_is_locked() {
        assert_eq!(judge(&uad_plugin(), true), Verdict::Locked);
    }

    #[test]
    fn normal_and_custom_permissions() {
        let mut acl = Acl { protected: false, aces: vec![allow(INHERITED, READ_EXECUTE, USERS)] };
        assert_eq!(judge(&acl, true), Verdict::Ok);
        acl.protected = true;
        assert_eq!(judge(&acl, true), Verdict::Custom);
        acl.aces.push(Ace { allow: false, ..allow(0, READ, "S-1-5-21-9") });
        assert_eq!(judge(&acl, true), Verdict::Denied);
    }

    #[test]
    fn read_without_execute_is_enough_for_plain_files_only() {
        let acl = Acl { protected: false, aces: vec![allow(0, READ, USERS)] };
        assert_eq!(judge(&acl, false), Verdict::Ok);
        assert_eq!(judge(&acl, true), Verdict::Locked);
    }

    #[test]
    fn open_folder_is_noticed_and_fixed_without_losing_read_access() {
        let v = judge_folder(&vst3_folder());
        assert_eq!(v.open_to, [EVERYONE]);
        assert!(!v.blocks_users && !v.from_parent);

        let fixed = repaired_folder(&vst3_folder());
        assert_eq!(judge_folder(&fixed), FolderVerdict::default());
        assert_eq!(to_sddl(&fixed), "D:");
    }

    #[test]
    fn read_access_is_added_when_nothing_else_grants_it() {
        let only = Acl { protected: true, aces: vec![allow(OICI, ALL, EVERYONE)] };
        let fixed = repaired_folder(&only);
        assert_eq!(judge_folder(&fixed), FolderVerdict::default());
        assert_eq!(to_sddl(&fixed), "D:P(A;OICI;0x1200a9;;;S-1-5-32-545)");
    }
}
