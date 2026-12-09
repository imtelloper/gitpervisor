//! macOS 로그인 창 서비스의 사본 저장소 `/Library/Application Support/Gitpervisor/remote-logon/` 검사 판정
//! (DOCS/remote-logon-screen-design.md §7.1 저장소 · §8.2 L1) — Windows `logon_store_check` 의 맥 판.
//!
//! 관리자(admin 그룹) 사용자는 root 가 아니어도 `/Library/Application Support` 에 폴더를 먼저 만들 수 있다 — "이미 있으면 그대로 쓴다"가
//! 아니라 링크 · 소유자 · 모드 · ACL 을 본다. 여기에는 판정만 있다. 실제 `lstat` · ACL 조회(L2 감독 · L3 승격 모드)는 OS 쪽 몫이다.

// L2 · L3 가 쓴다.
#![cfg_attr(not(test), allow(dead_code))]

use crate::logon_store_check::LogonStoreFileKind;

const ROOT_UID: u32 = 0;
const WHEEL_GID: u32 = 0;
const GROUP_OTHER_WRITE_BITS: u32 = 0o022;
const GROUP_OTHER_ALL_BITS: u32 = 0o077;

/// `lstat` 결과(따라가지 않는다) + ACL 유무.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogonMacStoreObservation {
    pub is_symlink: bool,
    pub is_directory: bool,
    /// 디렉터리 · 장치 · 소켓 · FIFO 가 아닌 일반 파일.
    pub is_regular_file: bool,
    pub owner_uid: u32,
    pub owner_gid: u32,
    /// `st_mode` — 종류 비트가 섞여 있어도 된다(권한 9비트만 본다).
    pub mode: u32,
    /// 확장 ACL 이 하나라도 있다(`acl_get_link_np` 가 항목을 준다). 우리는 저장소 폴더 · 비밀 파일에 ACL 을 붙이지 않는다 —
    /// ACL 은 모드 비트와 따로 남에게 쓰기를 줄 수 있으니 있으면 거절한다. 주인 읽기 ACL 이 붙는 `audit.log` 는 여기서 검사하지 않는다.
    pub has_extended_acl: bool,
    pub hard_link_count: u64,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonMacStoreDirectoryKind {
    /// `Gitpervisor/` — root 소유 · 남이 못 쓰면 된다(읽기 · 들어가기는 괜찮다).
    Parent,
    /// `remote-logon/` — root:wheel 0700.
    Store,
}

/// 거절 사유 — 감사 · `os_log` 에 경로와 함께 남긴다(경로는 부르는 쪽이 붙인다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonMacStoreRejection {
    SymbolicLink,
    NotDirectory,
    NotRegularFile,
    UntrustedOwner { uid: u32 },
    UntrustedGroup { gid: u32 },
    /// 그 자리에 허용하지 않는 그룹 · 기타 권한 비트가 있다(권한 9비트).
    PermissionsTooOpen { mode: u32 },
    ExtendedAcl,
    MultipleHardLinks { count: u64 },
    TooLarge { size_bytes: u64, max_bytes: u64 },
}

pub fn check_logon_mac_store_directory(observed: &LogonMacStoreObservation, kind: LogonMacStoreDirectoryKind) -> Result<(), LogonMacStoreRejection> {
    if observed.is_symlink {
        return Err(LogonMacStoreRejection::SymbolicLink);
    }
    if !observed.is_directory {
        return Err(LogonMacStoreRejection::NotDirectory);
    }
    if observed.owner_uid != ROOT_UID {
        return Err(LogonMacStoreRejection::UntrustedOwner { uid: observed.owner_uid });
    }
    // 새 폴더의 그룹은 BSD 규칙상 부모 것(`/Library/Application Support` = admin)을 물려받는다 — 승격 모드가 wheel 로 바꿔 둔다
    if kind == LogonMacStoreDirectoryKind::Store && observed.owner_gid != WHEEL_GID {
        return Err(LogonMacStoreRejection::UntrustedGroup { gid: observed.owner_gid });
    }
    let forbidden = match kind {
        LogonMacStoreDirectoryKind::Parent => GROUP_OTHER_WRITE_BITS,
        LogonMacStoreDirectoryKind::Store => GROUP_OTHER_ALL_BITS,
    };
    if observed.mode & forbidden != 0 {
        return Err(LogonMacStoreRejection::PermissionsTooOpen { mode: observed.mode & 0o777 });
    }
    if observed.has_extended_acl {
        return Err(LogonMacStoreRejection::ExtendedAcl);
    }
    Ok(())
}

/// 크기 상한은 Windows 와 같은 표([`LogonStoreFileKind::max_bytes`])를 쓴다.
pub fn check_logon_mac_store_file(observed: &LogonMacStoreObservation, kind: LogonStoreFileKind) -> Result<(), LogonMacStoreRejection> {
    if observed.is_symlink {
        return Err(LogonMacStoreRejection::SymbolicLink);
    }
    if !observed.is_regular_file {
        return Err(LogonMacStoreRejection::NotRegularFile);
    }
    if observed.owner_uid != ROOT_UID {
        return Err(LogonMacStoreRejection::UntrustedOwner { uid: observed.owner_uid });
    }
    if observed.mode & GROUP_OTHER_WRITE_BITS != 0 {
        return Err(LogonMacStoreRejection::PermissionsTooOpen { mode: observed.mode & 0o777 });
    }
    if observed.has_extended_acl {
        return Err(LogonMacStoreRejection::ExtendedAcl);
    }
    // 하드 링크가 둘 이상이면 같은 바이트가 사용자가 쓸 수 있는 다른 경로에도 있다
    if observed.hard_link_count != 1 {
        return Err(LogonMacStoreRejection::MultipleHardLinks { count: observed.hard_link_count });
    }
    if observed.size_bytes > kind.max_bytes() {
        return Err(LogonMacStoreRejection::TooLarge { size_bytes: observed.size_bytes, max_bytes: kind.max_bytes() });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use LogonMacStoreDirectoryKind::{Parent, Store};
    use LogonMacStoreRejection as R;

    const S_IFDIR: u32 = 0o040000;
    const S_IFREG: u32 = 0o100000;
    const ADMIN_GID: u32 = 80;
    const USER_UID: u32 = 501;

    fn dir(mode: u32, uid: u32, gid: u32) -> LogonMacStoreObservation {
        LogonMacStoreObservation {
            is_symlink: false,
            is_directory: true,
            is_regular_file: false,
            owner_uid: uid,
            owner_gid: gid,
            mode: S_IFDIR | mode,
            has_extended_acl: false,
            hard_link_count: 2,
            size_bytes: 128,
        }
    }

    fn file(mode: u32, size_bytes: u64) -> LogonMacStoreObservation {
        LogonMacStoreObservation { is_directory: false, is_regular_file: true, mode: S_IFREG | mode, hard_link_count: 1, size_bytes, ..dir(0, 0, 0) }
    }

    #[test]
    fn directory_table() {
        let table: &[(LogonMacStoreObservation, LogonMacStoreDirectoryKind, Result<(), R>)] = &[
            // 우리가 만드는 꼴
            (dir(0o700, 0, 0), Store, Ok(())),
            (dir(0o755, 0, 0), Parent, Ok(())),
            (dir(0o755, 0, ADMIN_GID), Parent, Ok(())),
            // 저장소는 남이 목록도 못 본다 · 그룹은 wheel
            (dir(0o750, 0, 0), Store, Err(R::PermissionsTooOpen { mode: 0o750 })),
            (dir(0o701, 0, 0), Store, Err(R::PermissionsTooOpen { mode: 0o701 })),
            (dir(0o700, 0, ADMIN_GID), Store, Err(R::UntrustedGroup { gid: ADMIN_GID })),
            // 부모: admin 그룹 쓰기(관리자 사용자가 저장소를 바꿔 끼운다) · 누구나 쓰기
            (dir(0o775, 0, ADMIN_GID), Parent, Err(R::PermissionsTooOpen { mode: 0o775 })),
            (dir(0o1777, 0, 0), Parent, Err(R::PermissionsTooOpen { mode: 0o777 })),
            // 관리자 사용자가 먼저 만든 폴더
            (dir(0o700, USER_UID, 0), Store, Err(R::UntrustedOwner { uid: USER_UID })),
            (dir(0o755, USER_UID, ADMIN_GID), Parent, Err(R::UntrustedOwner { uid: USER_UID })),
            (LogonMacStoreObservation { is_symlink: true, ..dir(0o700, 0, 0) }, Store, Err(R::SymbolicLink)),
            (LogonMacStoreObservation { is_directory: false, is_regular_file: true, ..dir(0o700, 0, 0) }, Store, Err(R::NotDirectory)),
            (LogonMacStoreObservation { has_extended_acl: true, ..dir(0o700, 0, 0) }, Store, Err(R::ExtendedAcl)),
            (LogonMacStoreObservation { has_extended_acl: true, ..dir(0o755, 0, 0) }, Parent, Err(R::ExtendedAcl)),
        ];
        for (observed, kind, expected) in table {
            assert_eq!(check_logon_mac_store_directory(observed, *kind), *expected, "{observed:?} {kind:?}");
        }
    }

    #[test]
    fn file_table_and_shared_size_limits() {
        for (kind, max) in [(LogonStoreFileKind::LogonJson, 64 * 1024), (LogonStoreFileKind::HostKey, 1024), (LogonStoreFileKind::RevokeRequest, 4 * 1024)] {
            assert_eq!(check_logon_mac_store_file(&file(0o600, max), kind), Ok(()), "{kind:?}");
            assert_eq!(check_logon_mac_store_file(&file(0o600, max + 1), kind), Err(R::TooLarge { size_bytes: max + 1, max_bytes: max }), "{kind:?}");
        }
        let kind = LogonStoreFileKind::HostKey;
        let table: &[(LogonMacStoreObservation, Result<(), R>)] = &[
            (file(0o644, 32), Ok(())),
            (file(0o664, 32), Err(R::PermissionsTooOpen { mode: 0o664 })),
            (file(0o602, 32), Err(R::PermissionsTooOpen { mode: 0o602 })),
            (LogonMacStoreObservation { owner_uid: USER_UID, ..file(0o600, 32) }, Err(R::UntrustedOwner { uid: USER_UID })),
            (LogonMacStoreObservation { is_symlink: true, ..file(0o600, 32) }, Err(R::SymbolicLink)),
            (LogonMacStoreObservation { is_regular_file: false, ..file(0o600, 32) }, Err(R::NotRegularFile)),
            (LogonMacStoreObservation { hard_link_count: 2, ..file(0o600, 32) }, Err(R::MultipleHardLinks { count: 2 })),
            (LogonMacStoreObservation { has_extended_acl: true, ..file(0o600, 32) }, Err(R::ExtendedAcl)),
        ];
        for (observed, expected) in table {
            assert_eq!(check_logon_mac_store_file(observed, kind), *expected, "{observed:?}");
        }
    }
}
