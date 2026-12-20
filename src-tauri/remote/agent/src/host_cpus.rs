//! 호스트의 논리 · 물리 코어 수 — 화면 코덱의 부호화 스레드 몫(`screen_codec_capture::screen_codec_threads`)만 쓴다. 비트열과는 무관하다.
//! 새 의존성 없이 센다: Windows `GetLogicalProcessorInformationEx`, Linux sysfs, macOS `sysctlbyname`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HostCpus {
    /// 이 프로세스가 쓸 수 있는 논리 프로세서(`native_capture::host_logical_cpus` — 벤치의 흉내 값을 따른다).
    pub(crate) logical: usize,
    /// 1 ≤ physical ≤ logical. logical > physical 이면 SMT 가 있는 PC 다.
    pub(crate) physical: usize,
}

/// 벤치(`tests/bench/remote-fps.mjs --physical`)가 흉내 낼 PC 의 물리 코어 수 — 이 PC 는 SMT 가 없어 논리 수만으로는 SMT 가 있는 PC 를 흉내 내지 못한다.
#[cfg(feature = "fake-agent")]
const FAKE_PHYSICAL_CPUS_ENV: &str = "GPV_REMOTE_FAKE_PHYSICAL_CPUS";

impl HostCpus {
    /// 이 PC. OS 가 세지 못하면 물리 = 논리 / 2 — 그때는 SMT 가 있는 PC 의 식(옛 식)과 같은 결과가 나온다.
    pub(crate) fn of_this_host() -> Self {
        #[cfg_attr(not(feature = "fake-agent"), allow(unused_mut))]
        let mut cpus = Self::from_counts(crate::native_capture::host_logical_cpus(), counted_cpus());
        #[cfg(feature = "fake-agent")]
        if let Some(physical) = std::env::var(FAKE_PHYSICAL_CPUS_ENV).ok().and_then(|text| text.trim().parse::<usize>().ok()).filter(|n| (1..=1024).contains(n)) {
            cpus.physical = physical.min(cpus.logical);
        }
        cpus
    }

    /// `available` = 쓸 수 있는 논리, `counted` = OS 가 센 전체 (물리, 논리). 쓸 수 있는 논리가 전체와 다르면(선호도 · 컨테이너 · 벤치의
    /// 흉내) 물리도 SMT 비율대로 맞춘다.
    pub(crate) fn from_counts(available: usize, counted: Option<(usize, usize)>) -> Self {
        let logical = available.max(1);
        let physical = match counted {
            Some((physical_all, logical_all)) if physical_all >= 1 && logical_all >= physical_all => physical_all * logical / logical_all,
            _ => logical / 2,
        };
        Self { logical, physical: physical.clamp(1, logical) }
    }
}

/// (물리, 논리). 세지 못하면 None.
#[cfg(windows)]
fn counted_cpus() -> Option<(usize, usize)> {
    use windows_sys::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX};
    let mut bytes = 0u32;
    // SAFETY: 버퍼 없이 크기만 묻는다 — 실패(ERROR_INSUFFICIENT_BUFFER)하며 필요한 크기를 `bytes` 에 쓴다.
    unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut bytes) };
    if bytes == 0 {
        return None;
    }
    // u64 로 잡아 레코드 머리의 정렬(8)을 맞춘다
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8)];
    // SAFETY: `buffer` 는 `bytes` 바이트 이상이고 정렬이 맞다. 함수는 `bytes` 를 넘겨 쓰지 않는다.
    let ok = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, buffer.as_mut_ptr().cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>(), &mut bytes) };
    if ok == 0 {
        agent_log!("the processor cores could not be counted: {}", std::io::Error::last_os_error());
        return None;
    }
    // SAFETY: u64 버퍼를 바이트로 다시 본다 — 길이는 함수가 채운 `bytes` 까지.
    let filled = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), (bytes as usize).min(buffer.len() * 8)) };
    processor_core_records(filled)
}

/// `RelationProcessorCore` 레코드의 열(가변 길이 — 레코드마다 `Size`)을 걷는다. 레코드 하나 = 물리 코어 하나, 논리 = 그 코어의 마스크 비트 수.
/// 코어 레코드의 `GroupCount` 는 늘 1 이다(Microsoft 문서) — 첫 마스크만 읽는다.
#[cfg(windows)]
fn processor_core_records(buffer: &[u8]) -> Option<(usize, usize)> {
    use std::mem::{offset_of, size_of};
    use windows_sys::Win32::System::SystemInformation::{GROUP_AFFINITY, PROCESSOR_RELATIONSHIP, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX};
    const SIZE_AT: usize = offset_of!(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Size);
    const MASK_AT: usize = offset_of!(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Anonymous) + offset_of!(PROCESSOR_RELATIONSHIP, GroupMask) + offset_of!(GROUP_AFFINITY, Mask);
    const MASK_BYTES: usize = size_of::<usize>();
    let (mut physical, mut logical, mut at) = (0usize, 0usize, 0usize);
    while at < buffer.len() {
        let record = &buffer[at..];
        let size = u32::from_ne_bytes(record.get(SIZE_AT..SIZE_AT + 4)?.try_into().ok()?) as usize;
        let mask = usize::from_ne_bytes(record.get(MASK_AT..MASK_AT + MASK_BYTES)?.try_into().ok()?);
        if size < MASK_AT + MASK_BYTES || size > record.len() {
            return None;
        }
        physical += 1;
        logical += mask.count_ones() as usize;
        at += size;
    }
    (physical >= 1 && logical >= physical).then_some((physical, logical))
}

#[cfg(target_os = "linux")]
fn counted_cpus() -> Option<(usize, usize)> {
    let root = std::path::Path::new("/sys/devices/system/cpu");
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) => {
            agent_log!("the processor cores could not be counted from {}: {error}", root.display());
            return None;
        }
    };
    let mut lists = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(number) = name.to_str().and_then(|name| name.strip_prefix("cpu")) else { continue };
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        // 오프라인 CPU 에는 topology 가 없다 — 세지 않는다. core_cpus_list 는 5.x 커널부터, 그 전 이름은 thread_siblings_list
        let topology = entry.path().join("topology");
        if let Some(list) = ["core_cpus_list", "thread_siblings_list"].iter().find_map(|file| std::fs::read_to_string(topology.join(file)).ok()) {
            lists.push(list);
        }
    }
    let physical = distinct_core_lists(lists.iter().map(String::as_str));
    (physical >= 1).then_some((physical, lists.len()))
}

/// CPU 마다 읽은 "같은 코어의 논리 CPU 목록" 줄에서 서로 다른 줄의 수 = 물리 코어 수.
#[cfg(any(target_os = "linux", test))]
fn distinct_core_lists<'a>(lists: impl IntoIterator<Item = &'a str>) -> usize {
    let mut seen: Vec<&str> = lists.into_iter().map(str::trim).collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len()
}

#[cfg(target_os = "macos")]
fn counted_cpus() -> Option<(usize, usize)> {
    let read = |name: &std::ffi::CStr| -> Option<usize> {
        let mut value: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>();
        // SAFETY: 이름은 NUL 로 끝나고, 값 버퍼는 c_int 하나 · 크기를 같이 넘긴다. 새 값은 넣지 않는다(null, 0).
        let status = unsafe { libc::sysctlbyname(name.as_ptr(), (&mut value as *mut libc::c_int).cast(), &mut size, std::ptr::null_mut(), 0) };
        if status != 0 {
            agent_log!("sysctl {name:?} could not be read: {}", std::io::Error::last_os_error());
            return None;
        }
        usize::try_from(value).ok()
    };
    Some((read(c"hw.physicalcpu")?, read(c"hw.logicalcpu")?))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn counted_cpus() -> Option<(usize, usize)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_follow_the_smt_ratio_of_what_this_process_may_use() {
        let cpus = |logical, physical| HostCpus { logical, physical };
        // 다 쓸 수 있으면 OS 가 센 그대로
        assert_eq!(HostCpus::from_counts(16, Some((8, 16))), cpus(16, 8));
        assert_eq!(HostCpus::from_counts(24, Some((24, 24))), cpus(24, 24));
        // 8 중 4 만 쓸 수 있는 SMT 2배 PC → 물리 2 · SMT 없는 PC(벤치가 이 PC 를 코어 넷으로 흉내) → 물리 4
        assert_eq!(HostCpus::from_counts(4, Some((4, 8))), cpus(4, 2));
        assert_eq!(HostCpus::from_counts(4, Some((24, 24))), cpus(4, 4));
        // 흉내 값이 실제보다 커도 비율대로
        assert_eq!(HostCpus::from_counts(16, Some((24, 24))), cpus(16, 16));
        // 세지 못함 · 말이 안 되는 값 → 물리 = 논리 / 2(옛 식과 같은 결과)
        assert_eq!(HostCpus::from_counts(8, None), cpus(8, 4));
        assert_eq!(HostCpus::from_counts(8, Some((0, 8))), cpus(8, 4));
        assert_eq!(HostCpus::from_counts(8, Some((16, 8))), cpus(8, 4));
        // 1 ≤ physical ≤ logical 은 어느 입력에서도 — 비율로 0 이 되는 경우(쓸 수 있는 논리 1, 전체 4 · 8)와 0 · 1 논리
        assert_eq!(HostCpus::from_counts(1, Some((4, 8))), cpus(1, 1));
        assert_eq!(HostCpus::from_counts(0, None), cpus(1, 1));
        assert_eq!(HostCpus::from_counts(1, None), cpus(1, 1));
        for available in 0..=64 {
            for counted in [None, Some((0, 0)), Some((1, 1)), Some((4, 8)), Some((10, 12)), Some((24, 24)), Some((64, 128))] {
                let got = HostCpus::from_counts(available, counted);
                assert!(1 <= got.physical && got.physical <= got.logical && got.logical == available.max(1), "{available} {counted:?} → {got:?}");
            }
        }
    }

    #[test]
    fn sysfs_core_lists_count_each_core_once() {
        // 4코어 8스레드(형제가 i 와 i+4) · 형제를 범위로 쓴 꼴 · SMT 없음
        assert_eq!(distinct_core_lists(["0,4\n", "1,5\n", "2,6\n", "3,7\n", "0,4\n", "1,5\n", "2,6\n", "3,7\n"]), 4);
        assert_eq!(distinct_core_lists(["0-1", "0-1", "2-3", "2-3"]), 2);
        assert_eq!(distinct_core_lists(["0", "1", "2"]), 3);
        assert_eq!(distinct_core_lists(std::iter::empty()), 0);
    }

    /// 세 OS 에서 도는 살아 있는 시험 — 세는 길이 0 이나 논리보다 큰 물리를 내면 빨갛다.
    #[test]
    fn this_host_counts_at_least_one_core_and_no_more_cores_than_logical_processors() {
        let cpus = HostCpus::of_this_host();
        assert!(1 <= cpus.physical && cpus.physical <= cpus.logical, "{cpus:?}");
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        {
            let (physical, logical) = counted_cpus().expect("this OS counts its cores");
            assert!(1 <= physical && physical <= logical, "{physical} cores, {logical} logical processors");
        }
    }

    #[cfg(windows)]
    #[test]
    fn processor_core_records_are_walked_by_their_size() {
        use std::mem::{offset_of, size_of};
        use windows_sys::Win32::System::SystemInformation::{GROUP_AFFINITY, PROCESSOR_RELATIONSHIP, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX};
        let mask_at = offset_of!(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Anonymous) + offset_of!(PROCESSOR_RELATIONSHIP, GroupMask) + offset_of!(GROUP_AFFINITY, Mask);
        let record = |size: usize, mask: usize| {
            let mut bytes = vec![0u8; size];
            bytes[offset_of!(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Size)..][..4].copy_from_slice(&(size as u32).to_ne_bytes());
            bytes[mask_at..][..size_of::<usize>()].copy_from_slice(&mask.to_ne_bytes());
            bytes
        };
        let full = size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
        // SMT 코어 둘(논리 0·1, 2·3) + SMT 없는 코어 하나, 레코드 크기가 서로 달라도
        let buffer = [record(full, 0b11), record(full + 8, 0b1100), record(full, 0b1_0000)].concat();
        assert_eq!(processor_core_records(&buffer), Some((3, 5)));
        // 잘린 레코드 · 크기 0(무한 루프가 되면 안 된다) · 빈 버퍼
        assert_eq!(processor_core_records(&buffer[..full + 3]), None);
        assert_eq!(processor_core_records(&record(full, 1)[..mask_at]), None);
        let mut zero = record(full, 1);
        zero[offset_of!(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Size)..][..4].copy_from_slice(&0u32.to_ne_bytes());
        assert_eq!(processor_core_records(&zero), None);
        assert_eq!(processor_core_records(&[]), None);
    }
}
