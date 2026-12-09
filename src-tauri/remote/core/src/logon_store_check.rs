//! 로그온 화면 서비스의 사본 저장소 `%ProgramData%\Gitpervisor\remote-logon\` 검사 판정과 보안 설명자(DOCS/remote-logon-screen-design.md §3.2 · 검토 C2).
//!
//! 표준 사용자는 `%ProgramData%` 아래에 폴더를 먼저 만들 수 있다 — "이미 있으면 그대로 쓴다"가 아니라 소유자 · DACL · 리파스를 본다.
//! 여기에는 판정만 있다. 실제 조회(`GetSecurityInfo` · `FILE_FLAG_OPEN_REPARSE_POINT`)와 설정은 P4b 서비스 본체 · P5 승격 단계 몫이다.

// P4b 서비스 본체가 쓴다.
#![cfg_attr(not(test), allow(dead_code))]

/// 부모 `%ProgramData%\Gitpervisor\`. `OW` 의 RC 는 소유자에게 암묵으로 주는 `READ_CONTROL` · `WRITE_DAC` 를 지운다(검토 L3).
pub const LOGON_STORE_PARENT_SDDL: &str = "O:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;BU)(A;OICI;RC;;;OW)";
/// 저장소 `remote-logon\` — 일반 사용자 · 비승격 관리자는 목록도 못 본다.
pub const LOGON_STORE_SDDL: &str = "O:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;RC;;;OW)";
/// net 프로세스 · 스레드(§4.1 2). `O:SY` 가 빠지면 소유자가 생성 토큰의 LocalService 로 잡혀 남의 LocalService 프로세스가 DACL 을
/// 고쳐 쓴 뒤 메모리(호스트 키)를 읽었다(P0 2 실측).
pub const LOGON_NET_PROCESS_SDDL: &str = "O:SYD:P(A;;GA;;;SY)";
/// `SetServiceObjectSecurity(DACL_SECURITY_INFORMATION)` 로 붙이는 서비스 DACL — `CreateServiceW` 기본값에서 IU · SU 의 `CR`(사용자 정의
/// 제어)만 뺐다(P0 12: 기본은 `CCLCSWLOCRRC`). SY · BA 줄은 기본값 그대로다.
pub const LOGON_SERVICE_DACL_SDDL: &str = "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWLORC;;;IU)(A;;CCLCSWLORC;;;SU)";

const SID_LOCAL_SYSTEM: &str = "S-1-5-18";
const SID_BUILTIN_ADMINISTRATORS: &str = "S-1-5-32-544";

const FILE_ADD_FILE: u32 = 0x2;
/// 이 비트가 하나라도 있는 허용 ACE 는 "쓰기 권한"이다 — 쓰기 · 추가 · 하위 삭제 · 속성 · DELETE · WRITE_DAC · WRITE_OWNER ·
/// 감사 ACL · MAXIMUM_ALLOWED · GENERIC_ALL · GENERIC_WRITE. 상속 전용(IO) ACE 도 가리지 않고 본다 — 자식에게 쓰기를 준다.
const WRITE_LIKE_ACCESS_MASK: u32 = 0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x100_0000 | 0x200_0000 | 0x1000_0000 | 0x4000_0000;

pub const LOGON_JSON_MAX_BYTES: u64 = 64 * 1024;
pub const LOGON_HOST_KEY_MAX_BYTES: u64 = 1024;
pub const LOGON_REVOKE_REQUEST_MAX_BYTES: u64 = 4 * 1024;

/// 주인 SID 를 SDDL 에 끼워 넣기 전에 모양만 본다 — `)(A;;GA;;;WD` 같은 꼬리가 섞이면 ACE 가 하나 더 생긴다.
pub fn is_plain_sid_string(sid: &str) -> bool {
    let Some(rest) = sid.strip_prefix("S-1-") else { return false };
    !rest.is_empty() && rest.split('-').all(|part| !part.is_empty() && part.len() <= 10 && part.bytes().all(|b| b.is_ascii_digit()))
}

/// `revoke-queue\` — SY · BA 전체 + 주인에게 파일 추가만(§3.2 표). SY · BA 는 적어 둬야 한다: `CreateDirectoryW` 에 DACL 을 직접 주면
/// 저장소의 상속 ACE 가 붙지 않고 보호된 DACL 로 남아, 서비스(SYSTEM)가 대기열을 못 열었다(VM 실측 — `storeRejected`).
pub fn logon_revoke_queue_sddl(owner_sid: &str) -> Option<String> {
    is_plain_sid_string(owner_sid).then(|| format!("O:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x2;;;{owner_sid})"))
}

/// `audit.log` — SY · BA 전체 + 주인 읽기. 주인은 서비스 기록을 읽기만 한다(§3.4). SY 를 적는 이유는 대기열과 같다 — 빠지면 첫 줄 뒤
/// 덧붙이기가 거부됐다(VM 실측).
pub fn logon_audit_log_sddl(owner_sid: &str) -> Option<String> {
    is_plain_sid_string(owner_sid).then(|| format!("O:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;{owner_sid})"))
}

/// 서비스(SYSTEM)가 저장소 폴더마다 해야 하는 일 — 관찰(`READ_CONTROL` · 속성) · 목록 · 파일 추가 · 하위 삭제(대기열 비우기 · 바꿔 끼우기).
pub const LOGON_SYSTEM_DIRECTORY_ACCESS: u32 = 0x1 | FILE_ADD_FILE | 0x40 | 0x80 | 0x2_0000 | 0x10_0000;
/// 서비스가 `audit.log` 를 여는 권한 — `FILE_APPEND_DATA | SYNCHRONIZE | FILE_READ_ATTRIBUTES`(logon_service_win32 `append_logon_store_log_line`).
pub const LOGON_SYSTEM_AUDIT_LOG_ACCESS: u32 = 0x4 | 0x80 | 0x10_0000;

/// 그 DACL 이 SYSTEM 에게 주는 권한 — 허용의 합에서 거부의 합을 뺀다(ACE 순서와 무관하게 받지 않는 쪽으로). 일반 권한(GA · GR · GW · GX)은
/// 파일 권한으로 펼친다. NULL DACL 은 전부다.
// ponytail: ACE 의 상속 전용(IO) 표시를 보지 않는다 — IO 만 SY 에게 주는 DACL 은 통과한다(우리가 만드는 설명자에는 없다). 관찰에 ACE 표시를 실어야 막힌다
pub fn logon_system_access(dacl: Option<&[LogonStoreAce]>) -> u32 {
    let Some(dacl) = dacl else { return u32::MAX };
    let expand = |mask: u32| {
        let mut expanded = mask & 0x0FFF_FFFF;
        for (generic, file) in [(0x1000_0000, 0x1F_01FF), (0x8000_0000, 0x12_0089), (0x4000_0000, 0x12_0116), (0x2000_0000, 0x12_00A0)] {
            if mask & generic != 0 {
                expanded |= file;
            }
        }
        expanded
    };
    let (mut allowed, mut denied) = (0u32, 0u32);
    for ace in dacl.iter().filter(|ace| sid_is(&ace.trustee_sid, SID_LOCAL_SYSTEM)) {
        if ace.allow {
            allowed |= expand(ace.access_mask);
        } else {
            denied |= expand(ace.access_mask);
        }
    }
    allowed & !denied
}

fn require_system_access(dacl: Option<&[LogonStoreAce]>, required: u32) -> Result<(), LogonStoreRejection> {
    let missing = required & !logon_system_access(dacl);
    if missing != 0 {
        return Err(LogonStoreRejection::SystemAccessMissing { missing });
    }
    Ok(())
}

/// 이미 있는 `audit.log` 에 서비스가 덧붙일 수 있는가 — 고치기 전 설명자로 만든 파일은 SY 가 없다. 승격 단계가 걸린 것을 옆으로 옮긴다.
pub fn check_logon_audit_log_access(observed: &LogonStoreDirectoryObservation) -> Result<(), LogonStoreRejection> {
    require_system_access(observed.dacl.as_deref(), LOGON_SYSTEM_AUDIT_LOG_ACCESS)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogonStoreAce {
    pub trustee_sid: String,
    pub allow: bool,
    pub access_mask: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogonStoreDirectoryObservation {
    pub is_reparse_point: bool,
    pub is_directory: bool,
    pub owner_sid: String,
    pub dacl_protected: bool,
    /// `None` = NULL DACL(모두에게 전부 허용).
    pub dacl: Option<Vec<LogonStoreAce>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogonStoreDirectoryKind {
    Parent,
    Store,
    /// 주인에게만 파일 추가(`0x2`)를 허용한다.
    RevokeQueue { owner_sid: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogonStoreFileObservation {
    pub is_reparse_point: bool,
    /// 디렉터리 · 장치 · 파이프가 아닌 일반 파일.
    pub is_regular_file: bool,
    pub hard_link_count: u32,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonStoreFileKind {
    LogonJson,
    HostKey,
    RevokeRequest,
}

impl LogonStoreFileKind {
    pub fn max_bytes(self) -> u64 {
        match self {
            Self::LogonJson => LOGON_JSON_MAX_BYTES,
            Self::HostKey => LOGON_HOST_KEY_MAX_BYTES,
            Self::RevokeRequest => LOGON_REVOKE_REQUEST_MAX_BYTES,
        }
    }
}

/// 거절 사유 — 감사 · 이벤트 로그에 경로와 함께 남긴다(경로는 부르는 쪽이 붙인다).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogonStoreRejection {
    ReparsePoint,
    NotDirectory,
    UntrustedOwner { owner_sid: String },
    DaclNotProtected,
    NullDacl,
    ForeignWriteAccess { trustee_sid: String, access_mask: u32 },
    NotRegularFile,
    MultipleHardLinks { count: u32 },
    TooLarge { size_bytes: u64, max_bytes: u64 },
    /// 서비스(SYSTEM)가 해야 하는 일의 권한이 없다 — 고치기 전 설명자로 만든 대기열 · `audit.log`(보호된 DACL 에 SY 없음).
    SystemAccessMissing { missing: u32 },
}

fn sid_is(sid: &str, expected: &str) -> bool {
    sid.trim().eq_ignore_ascii_case(expected)
}

pub fn check_logon_store_directory(observed: &LogonStoreDirectoryObservation, kind: &LogonStoreDirectoryKind) -> Result<(), LogonStoreRejection> {
    if observed.is_reparse_point {
        return Err(LogonStoreRejection::ReparsePoint);
    }
    if !observed.is_directory {
        return Err(LogonStoreRejection::NotDirectory);
    }
    if !sid_is(&observed.owner_sid, SID_LOCAL_SYSTEM) && !sid_is(&observed.owner_sid, SID_BUILTIN_ADMINISTRATORS) {
        return Err(LogonStoreRejection::UntrustedOwner { owner_sid: observed.owner_sid.clone() });
    }
    // 보호되지 않으면 %ProgramData% 의 상속 ACE(사용자 폴더 생성)가 섞인다 — 부모가 바뀌면 다시 상속받으니 ACE 만 보고 넘기지 않는다.
    // 회수 대기열은 방금 검사한 저장소 아래라 보호를 요구하지 않는다(만들 때는 보호한다 — 상속에 기대면 SY 가 빠졌다)
    if !observed.dacl_protected && !matches!(kind, LogonStoreDirectoryKind::RevokeQueue { .. }) {
        return Err(LogonStoreRejection::DaclNotProtected);
    }
    let Some(dacl) = &observed.dacl else { return Err(LogonStoreRejection::NullDacl) };
    for ace in dacl.iter().filter(|ace| ace.allow && ace.access_mask & WRITE_LIKE_ACCESS_MASK != 0) {
        let trusted = sid_is(&ace.trustee_sid, SID_LOCAL_SYSTEM) || sid_is(&ace.trustee_sid, SID_BUILTIN_ADMINISTRATORS);
        let owner_add_file_only = match kind {
            LogonStoreDirectoryKind::RevokeQueue { owner_sid } => {
                sid_is(&ace.trustee_sid, owner_sid) && ace.access_mask & WRITE_LIKE_ACCESS_MASK & !FILE_ADD_FILE == 0
            }
            LogonStoreDirectoryKind::Parent | LogonStoreDirectoryKind::Store => false,
        };
        if !trusted && !owner_add_file_only {
            return Err(LogonStoreRejection::ForeignWriteAccess { trustee_sid: ace.trustee_sid.clone(), access_mask: ace.access_mask });
        }
    }
    // 남이 못 쓰는 것만으로는 모자라다 — 서비스가 못 열면 그 저장소로는 받지 않는다. 걸리면 승격 단계가 옆으로 옮기고 새로 만든다(이미 켠 PC 복구)
    require_system_access(Some(dacl), LOGON_SYSTEM_DIRECTORY_ACCESS)
}

pub fn check_logon_store_file(observed: &LogonStoreFileObservation, kind: LogonStoreFileKind) -> Result<(), LogonStoreRejection> {
    if observed.is_reparse_point {
        return Err(LogonStoreRejection::ReparsePoint);
    }
    if !observed.is_regular_file {
        return Err(LogonStoreRejection::NotRegularFile);
    }
    // 하드 링크가 둘 이상이면 같은 바이트가 사용자가 쓸 수 있는 다른 경로에도 있다
    if observed.hard_link_count != 1 {
        return Err(LogonStoreRejection::MultipleHardLinks { count: observed.hard_link_count });
    }
    if observed.size_bytes > kind.max_bytes() {
        return Err(LogonStoreRejection::TooLarge { size_bytes: observed.size_bytes, max_bytes: kind.max_bytes() });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "S-1-5-21-1111-2222-3333-1001";
    const BU: &str = "S-1-5-32-545";
    const OW: &str = "S-1-3-4";
    const AU: &str = "S-1-5-11";

    fn aces_of(sddl: &str) -> Vec<&str> {
        let dacl = &sddl[sddl.find("D:").expect("DACL") + 2..];
        dacl.trim_start_matches('P').trim_matches(|c| c == '(' || c == ')').split(")(").collect()
    }

    fn ace_rights(ace: &str) -> &str {
        ace.split(';').nth(2).unwrap()
    }

    fn ace_trustee(ace: &str) -> &str {
        ace.split(';').nth(5).unwrap()
    }

    /// 테스트가 SDDL 을 관찰값으로 옮긴다 — 우리가 붙이는 설명자가 우리 검사를 통과하는지 보려고. 쓰는 권한 · SID 약어만 안다.
    fn observed_from_sddl(sddl: &str, owner_sid: &str) -> LogonStoreDirectoryObservation {
        let aces = aces_of(sddl)
            .into_iter()
            .map(|ace| {
                let access_mask = match ace_rights(ace) {
                    "FA" => 0x1F_01FF,
                    "FRFX" => 0x12_00A9,
                    "FR" => 0x12_0089,
                    "RC" => 0x2_0000,
                    "GA" => 0x1000_0000,
                    hex => u32::from_str_radix(hex.trim_start_matches("0x"), 16).unwrap(),
                };
                let trustee_sid = match ace_trustee(ace) {
                    "SY" => SID_LOCAL_SYSTEM,
                    "BA" => SID_BUILTIN_ADMINISTRATORS,
                    "BU" => BU,
                    "OW" => OW,
                    sid => sid,
                }
                .to_string();
                LogonStoreAce { trustee_sid, allow: ace.starts_with("A;"), access_mask }
            })
            .collect();
        LogonStoreDirectoryObservation {
            is_reparse_point: false,
            is_directory: true,
            owner_sid: owner_sid.into(),
            dacl_protected: sddl.contains("D:P"),
            dacl: Some(aces),
        }
    }

    #[test]
    fn sddl_constants_have_the_measured_shape() {
        for sddl in [LOGON_STORE_PARENT_SDDL, LOGON_STORE_SDDL, LOGON_NET_PROCESS_SDDL] {
            assert!(sddl.starts_with("O:SYD:P("), "소유자 SYSTEM · 보호된 DACL: {sddl}");
        }
        assert_eq!(LOGON_NET_PROCESS_SDDL, "O:SYD:P(A;;GA;;;SY)");
        // 저장소: SY · BA 전체 · OW 는 RC 만, BU 는 아예 없다
        let store = aces_of(LOGON_STORE_SDDL);
        assert_eq!(store.iter().map(|a| ace_trustee(a)).collect::<Vec<_>>(), ["SY", "BA", "OW"]);
        assert_eq!(ace_rights(store[2]), "RC");
        // 부모: BU 는 읽기 · 실행만
        let parent = aces_of(LOGON_STORE_PARENT_SDDL);
        assert_eq!(parent.iter().find(|a| ace_trustee(a) == "BU").map(|a| ace_rights(a)), Some("FRFX"));
        assert!(parent.iter().chain(&store).all(|a| a.contains("OICI")), "자식에게 상속돼야 한다");
    }

    #[test]
    fn service_dacl_drops_custom_control_for_interactive_and_service_users() {
        let aces = aces_of(LOGON_SERVICE_DACL_SDDL);
        assert!(!LOGON_SERVICE_DACL_SDDL.starts_with("D:P"));
        for trustee in ["IU", "SU"] {
            let ace = aces.iter().find(|a| ace_trustee(a) == trustee).unwrap_or_else(|| panic!("{trustee} 줄"));
            let rights = ace_rights(ace);
            let pairs: Vec<&str> = (0..rights.len()).step_by(2).map(|i| &rights[i..i + 2]).collect();
            assert_eq!(pairs, ["CC", "LC", "SW", "LO", "RC"], "{trustee} 는 조회만: {ace}");
        }
        // SY · BA 는 사용자 정의 제어(제어 코드 128 "다시 읽기")를 그대로 갖는다
        for trustee in ["SY", "BA"] {
            assert!(aces.iter().any(|a| ace_trustee(a) == trustee && ace_rights(a).contains("CR")), "{trustee}");
        }
    }

    #[test]
    fn owner_sid_sddl_rejects_injection() {
        assert_eq!(logon_revoke_queue_sddl(OWNER).as_deref(), Some("O:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x2;;;S-1-5-21-1111-2222-3333-1001)"));
        assert_eq!(logon_audit_log_sddl(OWNER).as_deref(), Some("O:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;S-1-5-21-1111-2222-3333-1001)"));
        for bad in ["", "S-1-", "S-1-5-21-1)(A;;GA;;;WD", "WD", "S-1-5--1", "s-1-5-18", "S-1-5-18 ", "S-1-5-99999999999"] {
            assert_eq!(logon_revoke_queue_sddl(bad), None, "{bad:?}");
            assert_eq!(logon_audit_log_sddl(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn our_own_descriptors_pass_our_own_check() {
        assert_eq!(check_logon_store_directory(&observed_from_sddl(LOGON_STORE_PARENT_SDDL, SID_LOCAL_SYSTEM), &LogonStoreDirectoryKind::Parent), Ok(()));
        assert_eq!(check_logon_store_directory(&observed_from_sddl(LOGON_STORE_SDDL, SID_LOCAL_SYSTEM), &LogonStoreDirectoryKind::Store), Ok(()));
        let queue = observed_from_sddl(&logon_revoke_queue_sddl(OWNER).unwrap(), SID_LOCAL_SYSTEM);
        assert_eq!(check_logon_store_directory(&queue, &LogonStoreDirectoryKind::RevokeQueue { owner_sid: OWNER.into() }), Ok(()));
        assert_eq!(check_logon_audit_log_access(&observed_from_sddl(&logon_audit_log_sddl(OWNER).unwrap(), SID_LOCAL_SYSTEM)), Ok(()));
        // 그 대기열 ACE 를 저장소에 두면 거절 — 주인 예외는 대기열에만 있다
        let mut store = observed_from_sddl(LOGON_STORE_SDDL, SID_LOCAL_SYSTEM);
        store.dacl.as_mut().unwrap().push(LogonStoreAce { trustee_sid: OWNER.into(), allow: true, access_mask: 0x2 });
        assert_eq!(
            check_logon_store_directory(&store, &LogonStoreDirectoryKind::Store),
            Err(LogonStoreRejection::ForeignWriteAccess { trustee_sid: OWNER.into(), access_mask: 0x2 })
        );
    }

    #[test]
    fn directory_rejections() {
        let good = || observed_from_sddl(LOGON_STORE_SDDL, SID_LOCAL_SYSTEM);
        let store = LogonStoreDirectoryKind::Store;
        assert_eq!(check_logon_store_directory(&LogonStoreDirectoryObservation { is_reparse_point: true, ..good() }, &store), Err(LogonStoreRejection::ReparsePoint));
        assert_eq!(check_logon_store_directory(&LogonStoreDirectoryObservation { is_directory: false, ..good() }, &store), Err(LogonStoreRejection::NotDirectory));
        assert_eq!(
            check_logon_store_directory(&LogonStoreDirectoryObservation { owner_sid: OWNER.into(), ..good() }, &store),
            Err(LogonStoreRejection::UntrustedOwner { owner_sid: OWNER.into() })
        );
        assert_eq!(check_logon_store_directory(&LogonStoreDirectoryObservation { owner_sid: SID_BUILTIN_ADMINISTRATORS.into(), ..good() }, &store), Ok(()));
        assert_eq!(check_logon_store_directory(&LogonStoreDirectoryObservation { dacl_protected: false, ..good() }, &store), Err(LogonStoreRejection::DaclNotProtected));
        assert_eq!(check_logon_store_directory(&LogonStoreDirectoryObservation { dacl: None, ..good() }, &store), Err(LogonStoreRejection::NullDacl));
        // 남의 쓰기: BU 폴더 생성(%ProgramData% 기본) · 인증 사용자 GENERIC_WRITE · Everyone GENERIC_ALL · 주인 WRITE_DAC
        for (trustee, mask) in [(BU, 0x4u32), (AU, 0x4000_0000), ("S-1-1-0", 0x1000_0000), (OWNER, 0x4_0000)] {
            let mut observed = good();
            observed.dacl.as_mut().unwrap().push(LogonStoreAce { trustee_sid: trustee.into(), allow: true, access_mask: mask });
            assert_eq!(
                check_logon_store_directory(&observed, &store),
                Err(LogonStoreRejection::ForeignWriteAccess { trustee_sid: trustee.into(), access_mask: mask }),
                "{trustee} {mask:#x}"
            );
        }
        // 거부 ACE · 읽기만 주는 허용 ACE 는 괜찮다
        let mut observed = good();
        observed.dacl.as_mut().unwrap().extend([
            LogonStoreAce { trustee_sid: BU.into(), allow: false, access_mask: 0x1F_01FF },
            LogonStoreAce { trustee_sid: BU.into(), allow: true, access_mask: 0x12_00A9 },
        ]);
        assert_eq!(check_logon_store_directory(&observed, &store), Ok(()));
    }

    #[test]
    fn system_access_is_required_where_the_service_works() {
        // 고치기 전 설명자(VM 실측: 보호된 DACL 에 주인 줄만 남았다) — 서비스가 대기열을 못 열고 audit.log 에 못 덧붙였다
        let queue_kind = LogonStoreDirectoryKind::RevokeQueue { owner_sid: OWNER.into() };
        let old_queue = observed_from_sddl(&format!("O:SYD:P(A;;0x2;;;{OWNER})"), SID_LOCAL_SYSTEM);
        assert_eq!(check_logon_store_directory(&old_queue, &queue_kind), Err(LogonStoreRejection::SystemAccessMissing { missing: LOGON_SYSTEM_DIRECTORY_ACCESS }));
        let old_audit = observed_from_sddl(&format!("O:SYD:P(A;;FR;;;{OWNER})"), SID_LOCAL_SYSTEM);
        assert_eq!(check_logon_audit_log_access(&old_audit), Err(LogonStoreRejection::SystemAccessMissing { missing: LOGON_SYSTEM_AUDIT_LOG_ACCESS }));
        // 저장소도 같다 — SY 읽기만이면 하위 삭제 · 파일 추가가 빠진다
        let read_only = observed_from_sddl("O:SYD:P(A;OICI;FR;;;SY)(A;OICI;FA;;;BA)", SID_LOCAL_SYSTEM);
        assert_eq!(check_logon_store_directory(&read_only, &LogonStoreDirectoryKind::Store), Err(LogonStoreRejection::SystemAccessMissing { missing: 0x2 | 0x40 }));
        // 일반 권한은 펼쳐 본다 · 거부는 허용보다 앞선다 · NULL DACL 은 전부다
        assert_eq!(check_logon_store_directory(&observed_from_sddl("O:SYD:P(A;;GA;;;SY)", SID_LOCAL_SYSTEM), &LogonStoreDirectoryKind::Store), Ok(()));
        let mut denied = observed_from_sddl(LOGON_STORE_SDDL, SID_LOCAL_SYSTEM);
        denied.dacl.as_mut().unwrap().insert(0, LogonStoreAce { trustee_sid: SID_LOCAL_SYSTEM.into(), allow: false, access_mask: 0x40 });
        assert_eq!(check_logon_store_directory(&denied, &LogonStoreDirectoryKind::Store), Err(LogonStoreRejection::SystemAccessMissing { missing: 0x40 }));
        assert_eq!(logon_system_access(None), u32::MAX);
    }

    #[test]
    fn revoke_queue_allows_owner_add_file_only() {
        let kind = LogonStoreDirectoryKind::RevokeQueue { owner_sid: OWNER.into() };
        let with = |trustee: &str, mask: u32| {
            let mut observed = observed_from_sddl(LOGON_STORE_SDDL, SID_LOCAL_SYSTEM);
            observed.dacl_protected = false;
            observed.dacl.as_mut().unwrap().push(LogonStoreAce { trustee_sid: trustee.into(), allow: true, access_mask: mask });
            check_logon_store_directory(&observed, &kind)
        };
        assert_eq!(with(OWNER, 0x2), Ok(()));
        assert_eq!(with(&OWNER.to_lowercase(), 0x2 | 0x10_0000), Ok(()), "SYNCHRONIZE 는 쓰기가 아니다");
        assert!(with(OWNER, 0x2 | 0x4).is_err(), "하위 폴더 추가");
        assert!(with(OWNER, 0x40).is_err(), "하위 삭제 — 남의 요청을 지울 수 있다");
        assert!(with(BU, 0x2).is_err(), "주인이 아닌 사용자");
    }

    #[test]
    fn file_rejections_and_size_limits() {
        let good = |size_bytes| LogonStoreFileObservation { is_reparse_point: false, is_regular_file: true, hard_link_count: 1, size_bytes };
        for (kind, max) in [
            (LogonStoreFileKind::LogonJson, 64 * 1024),
            (LogonStoreFileKind::HostKey, 1024),
            (LogonStoreFileKind::RevokeRequest, 4 * 1024),
        ] {
            assert_eq!(check_logon_store_file(&good(max), kind), Ok(()), "{kind:?}");
            assert_eq!(check_logon_store_file(&good(max + 1), kind), Err(LogonStoreRejection::TooLarge { size_bytes: max + 1, max_bytes: max }), "{kind:?}");
        }
        let kind = LogonStoreFileKind::HostKey;
        assert_eq!(check_logon_store_file(&LogonStoreFileObservation { is_reparse_point: true, ..good(32) }, kind), Err(LogonStoreRejection::ReparsePoint));
        assert_eq!(check_logon_store_file(&LogonStoreFileObservation { is_regular_file: false, ..good(32) }, kind), Err(LogonStoreRejection::NotRegularFile));
        assert_eq!(
            check_logon_store_file(&LogonStoreFileObservation { hard_link_count: 2, ..good(32) }, kind),
            Err(LogonStoreRejection::MultipleHardLinks { count: 2 })
        );
    }
}
