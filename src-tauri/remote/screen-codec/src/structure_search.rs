//! 구조층 인코더 — 바뀐 블록을 찾고, 블록마다 채우기 · 복사 후보를 **제안**한다. 비트는 쓰지 않는다: 방식(묶음 안의 채우기 · 복사 ·
//! 무손실 화소, 또는 변환)은 `difference` 가 제안과 무손실 · 변환 추정을 같은 비용 J = D + λR 로 견줘 정하고, 정한 뒤에 `write` 가
//! `structure_layer` 의 문법으로 쓴다. 단색 블록도 복사 후보를 찾고(직전 벡터 · 찾기 절제 셈에는 넣지 않는다), 찾은 복사도 다른 방식과 비용으로 견준다.
//!
//! 복사할 곳 찾기는 rsync(A. Tridgell · P. Mackerras, 1996) 식 비대칭이다: 표에는 격자에 맞춘 8x8 블록(직전 화면 · 타일 기억의 블록)만
//! 넣고, 직전 벡터(rep)로 못 맞힌 블록은 그 주변 64위치의 창을 굴려 조회한다. 적중은 후보일 뿐이고 화소를 끝까지 비교해 확정한다.
//! 표는 화면 전체에 하나이고, 블록마다 독립으로 찾는다. 변화는 원본끼리 비교해 찾는다 — 그래서 이 상태는 직전에 보낸 장의 원본과,
//! 원본으로 만든 타일 기억을 따로 든다.
//!
//! 한 장의 순서와 나눠 하는 방법. 어느 단계도 결과가 스레드 수에 따라 달라지지 않는다:
//! 1. 블록 줄마다(나눠서): 바뀐 블록 찾기, 바뀐 블록의 단색 여부 · 해시.
//! 2. 타일 기억에 넣기: 넣을 타일 · 칸 고르기는 차례로, 타일 복사는 나눠서.
//! 3. 블록 제안: 표는 읽기만 한다. 이번 장 안에서 앞서 그린 곳은 따로 만든 "같은 화면 표" 로 찾는다. 블록 2줄 띠로 나눠 동시에 정하되,
//!    결과는 래스터 순서로 차례로 정한 것과 같다(`propose_blocks`). 굴려 찾기 절제(적중률)만 띠마다 따로 센다.
//! 4. 원본 갱신(바뀐 블록만) · 표 고치기(해시 윗비트로 나눈 조각마다 — 조각끼리 버킷 · 비트맵이 겹치지 않아 차례로 고친 것과 같다).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use crate::binary_range_coder::RangeEncoder;
use crate::encoder_threads::EncoderThreads;
use crate::structure_hash::{block_hash, prefetch, window_hashes_8x8};
use crate::structure_layer::*;

const EMPTY_ENTRY: u32 = u32::MAX;
const TILE_ENTRY_BIT: u32 = 1 << 31;
const TABLE_BUCKET_BITS: u32 = 17;
const TABLE_FILTER_BITS: u32 = 21;
const TABLE_WAYS: usize = 4;
const TABLE_PARTITION_BITS: u32 = 4;
const TABLE_PARTITIONS: usize = 1 << TABLE_PARTITION_BITS;
/// 타일의 블록이 이만큼(%) 이상 바뀌면 바뀌기 전 모습을 타일 기억에 넣는다. 직전 장에 타일 기억에서 복사할 곳을 찾은 타일은
/// 블록 하나만 바뀌어도 넣는다 — 몇 장 걸러 되돌아오는 내용(흐르는 차트 · 깜빡임)은 바뀐 블록이 적어도 다시 쓰인다. 모든 타일을
/// 그렇게 넣으면 한 번 쓰고 마는 내용(반투명 창의 장마다 다른 화소)이 오래된 배경을 칸에서 밀어낸다(glass_window 무손실 +10%).
const TILE_PUSH_CHANGED_PERCENT: usize = 50;
const DECISION_BAND_BLOCK_ROWS: usize = 2;
/// 띠마다 처음 이만큼은 늘 굴려 찾고, 그 뒤엔 적중률이 1/8 이상일 때만, 아니면 16블록에 하나만 찾는다(1080p 한 장에 약 540번 = 띠로 나누기 전의 512).
const SCAN_ALWAYS_PER_BAND: u32 = 8;
const SCAN_HIT_RATE_INVERSE: u32 = 8;
const SCAN_PROBE_EVERY: u32 = 16;
/// `frequent_motion_vectors` 가 세는 서로 다른 벡터의 상한 — 그 뒤에 처음 나온 벡터는 세지 않는다(많이 쓰인 벡터는 대개 일찍 나온다).
const MOTION_VECTOR_TALLY_LIMIT: usize = 16;

#[derive(Clone, Copy)]
struct TableUpdate {
    hash: u32,
    entry_position: u32,
    remove: bool,
}

/// 표 고치기를 해시 조각별로 모은 것(조각 안에서는 넣은 순서 그대로 적용한다).
struct TableUpdates {
    by_partition: Vec<Vec<TableUpdate>>,
}

impl TableUpdates {
    fn new() -> TableUpdates {
        TableUpdates { by_partition: (0..TABLE_PARTITIONS).map(|_| Vec::new()).collect() }
    }

    fn push(&mut self, hash: u32, entry_position: u32, remove: bool) {
        self.by_partition[(hash >> (32 - TABLE_PARTITION_BITS)) as usize].push(TableUpdate { hash, entry_position, remove });
    }

    fn clear(&mut self) {
        self.by_partition.iter_mut().for_each(Vec::clear);
    }
}

/// 격자 블록 해시표. 항목 = [타일 기억 1비트][해시 꼬리표][자리]. 꼬리표가 맞아도 후보일 뿐이다(화소 비교로 확정).
struct BlockHashTable {
    position_bits: u32,
    tag_bits: u32,
    entries: Vec<u32>,
    /// 버킷보다 촘촘한 "있을지도" 비트맵 — 빈 버킷을 메모리에서 읽지 않으려고 둔다
    filter: Vec<u64>,
    stale: usize,
}

impl BlockHashTable {
    fn new(position_bits: u32) -> BlockHashTable {
        let tag_bits = 31 - position_bits;
        assert!(tag_bits >= TABLE_FILTER_BITS - TABLE_BUCKET_BITS && TABLE_BUCKET_BITS + tag_bits <= 32);
        BlockHashTable {
            position_bits,
            tag_bits,
            entries: vec![EMPTY_ENTRY; (1usize << TABLE_BUCKET_BITS) * TABLE_WAYS],
            filter: vec![0; (1usize << TABLE_FILTER_BITS) / 64],
            stale: 0,
        }
    }

    #[inline]
    fn may_contain(&self, hash: u32) -> bool {
        let i = (hash >> (32 - TABLE_FILTER_BITS)) as usize;
        self.filter[i >> 6] >> (i & 63) & 1 != 0
    }

    #[inline]
    fn bucket(&self, hash: u32) -> usize {
        (hash >> (32 - TABLE_BUCKET_BITS)) as usize * TABLE_WAYS
    }

    #[inline]
    fn tag(&self, hash: u32) -> u32 {
        hash >> (32 - TABLE_BUCKET_BITS - self.tag_bits) & ((1 << self.tag_bits) - 1)
    }

    #[inline]
    fn entry_tag(&self, entry: u32) -> u32 {
        entry >> self.position_bits & ((1 << self.tag_bits) - 1)
    }

    #[inline]
    fn entry_position(&self, entry: u32) -> u32 {
        entry & ((1 << self.position_bits) - 1)
    }

    /// 조각마다 따로 고친다. 넣기는 버킷 맨 앞에(가장 오래된 것이 밀려난다), 빼기는 같은 항목 하나를 뺀다.
    fn apply(&mut self, updates: &TableUpdates, threads: &EncoderThreads) {
        let entries_per_partition = self.entries.len() / TABLE_PARTITIONS;
        let filter_words_per_partition = self.filter.len() / TABLE_PARTITIONS;
        let (position_bits, tag_bits) = (self.position_bits, self.tag_bits);
        let partitions: Vec<Mutex<(&mut [u32], &mut [u64])>> = self
            .entries
            .chunks_mut(entries_per_partition)
            .zip(self.filter.chunks_mut(filter_words_per_partition))
            .map(Mutex::new)
            .collect();
        let removed = AtomicUsize::new(0);
        threads.run(TABLE_PARTITIONS, &|partition| {
            let list = &updates.by_partition[partition];
            if list.is_empty() {
                return;
            }
            let mut guard = partitions[partition].lock().unwrap_or_else(|e| e.into_inner());
            let (entries, filter) = &mut *guard;
            let mut removed_here = 0;
            for update in list {
                let hash = update.hash;
                let bucket = (hash >> (32 - TABLE_BUCKET_BITS)) as usize * TABLE_WAYS % entries_per_partition;
                let tag = hash >> (32 - TABLE_BUCKET_BITS - tag_bits) & ((1 << tag_bits) - 1);
                let entry = update.entry_position | tag << position_bits;
                let ways = &mut entries[bucket..bucket + TABLE_WAYS];
                if update.remove {
                    if let Some(i) = ways.iter().position(|&x| x == entry) {
                        ways.copy_within(i + 1.., i);
                        ways[TABLE_WAYS - 1] = EMPTY_ENTRY;
                        removed_here += 1;
                    }
                } else {
                    ways.copy_within(0..TABLE_WAYS - 1, 1);
                    ways[0] = entry;
                    let i = (hash >> (32 - TABLE_FILTER_BITS)) as usize % (filter_words_per_partition * 64);
                    filter[i >> 6] |= 1 << (i & 63);
                }
            }
            removed.fetch_add(removed_here, Ordering::Relaxed);
        });
        self.stale += removed.into_inner();
    }

    /// 빼낸 항목의 비트맵 비트는 남는다(거짓 양성만 는다). 많이 쌓이면 표에서 다시 만든다.
    fn rebuild_filter_when_stale(&mut self) {
        if self.stale < (1usize << TABLE_BUCKET_BITS) {
            return;
        }
        self.stale = 0;
        self.filter.fill(0);
        let extra_bits = TABLE_FILTER_BITS - TABLE_BUCKET_BITS;
        let shift = self.tag_bits - extra_bits;
        for (bucket, ways) in self.entries.chunks(TABLE_WAYS).enumerate() {
            for &entry in ways {
                if entry == EMPTY_ENTRY {
                    break;
                }
                let i = bucket << extra_bits | (self.entry_tag(entry) >> shift) as usize;
                self.filter[i >> 6] |= 1 << (i & 63);
            }
        }
    }
}

/// 이번 장에서 바뀐 블록의 지금 내용(격자 블록 해시 → 블록 번호). 같은 화면 복사 후보를 찾는다.
/// 래스터 순서로 넣고 버킷마다 **먼저** 넣은 넷을 남긴다 — 블록 k 는 k 보다 앞선 블록만 소스로 쓸 수 있어 앞쪽을 남겨야 쓸 데가 있다.
/// 크기는 바뀐 블록 수에 맞춰 장마다 다시 잡는다(타자 한 글자에 표 전체를 비우지 않는다).
struct SameFrameTable {
    bucket_bits: u32,
    /// (블록 번호, 해시) — 해시를 같이 들어 후보마다 블록 해시 배열을 따로 읽지 않는다
    entries: Vec<(u32, u32)>,
    /// 버킷당 16비트 "있을지도" — 창 64위치 대부분은 여기서 끝난다
    filter: Vec<u64>,
}

impl SameFrameTable {
    fn rebuild(&mut self, changed_blocks: &[u32], block_hashes: &[u32]) {
        let buckets = (changed_blocks.len() / 2).next_power_of_two().max(64);
        self.bucket_bits = buckets.trailing_zeros();
        self.entries.clear();
        self.entries.resize(buckets * TABLE_WAYS, (EMPTY_ENTRY, 0));
        self.filter.clear();
        self.filter.resize(buckets / 4, 0);
        for &k in changed_blocks {
            let hash = block_hashes[k as usize];
            let i = self.filter_index(hash);
            self.filter[i >> 6] |= 1 << (i & 63);
            let bucket = self.bucket(hash);
            if let Some(free) = self.entries[bucket..bucket + TABLE_WAYS].iter_mut().find(|e| e.0 == EMPTY_ENTRY) {
                *free = (k, hash);
            }
        }
    }

    #[inline]
    fn bucket(&self, hash: u32) -> usize {
        (hash >> (32 - self.bucket_bits)) as usize * TABLE_WAYS
    }

    #[inline]
    fn filter_index(&self, hash: u32) -> usize {
        (hash >> (32 - self.bucket_bits - 4)) as usize
    }

    #[inline]
    fn may_contain(&self, hash: u32) -> bool {
        let i = self.filter_index(hash);
        self.filter[i >> 6] >> (i & 63) & 1 != 0
    }
}

/// 64 위치를 블록 원점과의 거리 순으로(겹침이 큰 창의 후보를 먼저 시험한다).
fn nearest_first_scan_order() -> [u8; 64] {
    let mut order: Vec<u8> = (0..64).collect();
    order.sort_by_key(|&i| {
        let (dx, dy) = ((i % 8) as i32 - 4, (i / 8) as i32 - 4);
        dx.abs() + dy.abs()
    });
    order.try_into().unwrap_or_else(|_| unreachable!())
}

/// 블록 하나를 굴려 찾은 결과(직전 벡터와 무관한 부분).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanMemo {
    NotScanned,
    Missed,
    Found(CopyVector),
}

/// 바뀐 8x8 블록 하나에 대한 제안. 무손실 화소는 늘 후보라 적지 않는다.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct BlockProposal {
    pub(crate) changed: bool,
    /// 단색이면 그 색
    pub(crate) fill: Option<u32>,
    /// 화소까지 맞는 복사 벡터(직전 벡터 넷을 먼저, 없으면 주변 창을 굴려 찾은 첫 것)
    pub(crate) copy: Option<CopyVector>,
}

/// 띠 사이로 넘기는 결정 상태: 직전 벡터 넷(MTF).
#[derive(Clone, Copy, PartialEq, Eq)]
struct RecentVectors {
    vectors: [CopyVector; 4],
    count: usize,
}

/// 블록 결정이 읽는 것. 결정하는 동안 아무것도 바뀌지 않으므로 띠마다 동시에 읽는다.
struct BlockDecisionInputs<'a> {
    geometry: StructureGeometry,
    picture: &'a [u32],
    previous: &'a [u32],
    tile_memory: &'a TileMemory,
    table: &'a BlockHashTable,
    same_frame_table: &'a SameFrameTable,
    changed: &'a [bool],
    flat: &'a [bool],
    scan_order: &'a [u8; 64],
}

impl BlockDecisionInputs<'_> {
    fn matches(&self, v: CopyVector, x: usize, y: usize, k: usize) -> bool {
        let StructureGeometry { width, height, blocks_wide, .. } = self.geometry;
        match v.source {
            SOURCE_PREVIOUS | SOURCE_SAME_FRAME => {
                let (sx, sy) = (x as i64 + v.dx as i64, y as i64 + v.dy as i64);
                if sx < 0 || sy < 0 || sx as usize + 8 > width || sy as usize + 8 > height || (v.dx == 0 && v.dy == 0) {
                    return false;
                }
                let (sx, sy) = (sx as usize, sy as usize);
                if v.source == SOURCE_SAME_FRAME && (sy + 7) / 8 * blocks_wide + (sx + 7) / 8 >= k {
                    return false;
                }
                let source = if v.source == SOURCE_PREVIOUS { self.previous } else { self.picture };
                same_block(self.picture, y * width + x, width, source, sy * width + sx, width)
            }
            source => {
                let slot = (source - SOURCE_TILE_MEMORY) as usize;
                if slot >= self.tile_memory.filled_slots() {
                    return false;
                }
                let (ox, oy) = ((x % TILE_EDGE) as i64 + v.dx as i64, (y % TILE_EDGE) as i64 + v.dy as i64);
                if ox < 0 || oy < 0 || ox as usize + 8 > TILE_EDGE || oy as usize + 8 > TILE_EDGE {
                    return false;
                }
                same_block(self.picture, y * width + x, width, self.tile_memory.slot(slot), oy as usize * TILE_EDGE + ox as usize, TILE_EDGE)
            }
        }
    }

    /// 띠 하나(`proposals` = 블록 `first_block` 부터)의 제안을 내고 띠 끝의 직전 벡터 넷을 돌려준다. 굴려 찾기 절제는 띠 안에서만 센다.
    /// `memo` 는 굴려 찾은 결과 — 같은 띠를 다른 시작 상태로 다시 정할 때 그대로 쓴다(처음 정할 때 비운다).
    fn propose_band(&self, first_block: usize, proposals: &mut [BlockProposal], memo: &mut [ScanMemo], start: RecentVectors) -> RecentVectors {
        let StructureGeometry { width, blocks_wide, .. } = self.geometry;
        let picture = self.picture;
        let RecentVectors { vectors: mut recent, count: mut recent_count } = start;
        let (mut scans, mut scan_hits, mut needed) = (0u32, 0u32, 0u32);
        let mut window_hashes = [0u32; 64];
        for (i, proposal) in proposals.iter_mut().enumerate() {
            let k = first_block + i;
            if !self.changed[k] {
                *proposal = BlockProposal::default();
                continue;
            }
            let (x, y) = (k % blocks_wide * 8, k / blocks_wide * 8);
            let fill = self.flat[k].then(|| picture[y * width + x]);
            let copy = 'search: {
                if let Some(at) = recent[..recent_count].iter().position(|&v| self.matches(v, x, y, k)) {
                    let vector = recent[at];
                    move_to_front(&mut recent, &mut recent_count, vector);
                    break 'search Some(vector);
                }
                needed += 1;
                let allowed = scans < SCAN_ALWAYS_PER_BAND || scan_hits * SCAN_HIT_RATE_INVERSE >= scans || needed % SCAN_PROBE_EVERY == 0;
                if !allowed {
                    break 'search None;
                }
                scans += 1;
                if memo[i] == ScanMemo::NotScanned {
                    memo[i] = match self.scan(x, y, k, &mut window_hashes) {
                        Some(vector) => ScanMemo::Found(vector),
                        None => ScanMemo::Missed,
                    };
                }
                let ScanMemo::Found(v) = memo[i] else {
                    break 'search None;
                };
                scan_hits += 1;
                move_to_front(&mut recent, &mut recent_count, v);
                Some(v)
            };
            *proposal = BlockProposal { changed: true, fill, copy };
        }
        RecentVectors { vectors: recent, count: recent_count }
    }

    /// 블록 주변 64위치의 창을 모두 조회해 화소까지 맞는 복사를 찾는다. 직전 화면 < 같은 화면 < 타일 기억 순(벡터가 싸고 rep 로 이어지기 쉬운
    /// 쪽 먼저), 같은 종류 안에서는 창이 블록에 가까운 순이다. 후보 수를 묶지 않는다 — 단색 자리의 똑같은 후보가 상한을 채우면 글자에 맞는
    /// 후보가 밀려난다(흐르는 차트가 20% 커졌다). 직전 벡터와 무관하다 — 그래서 결과를 띠 다시 정하기에 다시 쓴다.
    fn scan(&self, x: usize, y: usize, k: usize, window_hashes: &mut [u32; 64]) -> Option<CopyVector> {
        let StructureGeometry { width, height, blocks_wide, .. } = self.geometry;
        let x0 = (x as isize - 4).clamp(0, width as isize - 15) as usize;
        let y0 = (y as isize - 4).clamp(0, height as isize - 15) as usize;
        window_hashes_8x8(self.picture, width, x0, y0, window_hashes);
        let (table, same_frame) = (self.table, self.same_frame_table);
        // 1단: 비트맵으로 거르고 버킷을 미리 당긴다. 2단: 버킷을 읽는다(메모리 지연을 겹친다)
        let mut lookups = [0u8; 64];
        let mut lookup_count = 0;
        for &o in self.scan_order {
            let hash = window_hashes[o as usize];
            let in_table = table.may_contain(hash);
            if !in_table && !same_frame.may_contain(hash) {
                continue;
            }
            if in_table {
                prefetch(&table.entries, table.bucket(hash));
            }
            lookups[lookup_count] = o;
            lookup_count += 1;
        }
        let (mut in_same_frame, mut in_tile_memory) = (None, None);
        let keep_first_match = |found: &mut Option<CopyVector>, v: CopyVector| {
            if found.is_none() && self.matches(v, x, y, k) {
                *found = Some(v);
            }
        };
        for &o in &lookups[..lookup_count] {
            let o = o as usize;
            let hash = window_hashes[o];
            let (px, py) = ((x0 + o % 8) as i32, (y0 + o / 8) as i32);
            let grid_vector = |source: u32, position: usize| CopyVector { source, dx: (position % blocks_wide * 8) as i32 - px, dy: (position / blocks_wide * 8) as i32 - py };
            if table.may_contain(hash) {
                let (bucket, tag) = (table.bucket(hash), table.tag(hash));
                for &entry in &table.entries[bucket..bucket + TABLE_WAYS] {
                    if entry == EMPTY_ENTRY {
                        break;
                    }
                    if table.entry_tag(entry) != tag {
                        continue;
                    }
                    let position = table.entry_position(entry);
                    if entry & TILE_ENTRY_BIT != 0 {
                        let (slot, i) = (position / 64, position % 64);
                        let (ax, ay) = ((i % 8 * 8) as i32 + x as i32 - px, (i / 8 * 8) as i32 + y as i32 - py);
                        let v = CopyVector { source: SOURCE_TILE_MEMORY + slot, dx: ax - (x % TILE_EDGE) as i32, dy: ay - (y % TILE_EDGE) as i32 };
                        keep_first_match(&mut in_tile_memory, v);
                    } else {
                        let v = grid_vector(SOURCE_PREVIOUS, position as usize);
                        if self.matches(v, x, y, k) {
                            return Some(v);
                        }
                        keep_first_match(&mut in_same_frame, CopyVector { source: SOURCE_SAME_FRAME, ..v });
                    }
                }
            }
            if same_frame.may_contain(hash) {
                let bucket = same_frame.bucket(hash);
                for &(block, block_hash) in &same_frame.entries[bucket..bucket + TABLE_WAYS] {
                    // 래스터 순서로 넣었으므로 k 이상이 나오면 뒤도 모두 k 이상이다(빈 칸 = u32::MAX 도 여기서 끝난다)
                    if block as usize >= k {
                        break;
                    }
                    if block_hash == hash {
                        keep_first_match(&mut in_same_frame, grid_vector(SOURCE_SAME_FRAME, block as usize));
                    }
                }
            }
        }
        in_same_frame.or(in_tile_memory)
    }
}

pub(crate) struct StructureSearch {
    geometry: StructureGeometry,
    model: StructureModel,
    /// 이번 장에 쓸 명령: `propose` 가 타일 넣기를 채우고, 방식 결정이 블록 명령 · MB 방식을 채운 뒤 `write` 가 쓴다
    frame: StructureFrame,
    proposals: Vec<BlockProposal>,
    /// 직전에 보낸 장의 원본(0x00RRGGBB). 바뀐 블록만 고쳐 쓴다
    original: Vec<u32>,
    /// 원본으로 만든 타일 기억 — 화소 비교용(복원 화면 쪽 기억은 `StructureReconstruction` 이 든다)
    tile_memory: TileMemory,
    changed: Vec<bool>,
    changed_blocks: Vec<u32>,
    flat: Vec<bool>,
    previous_hashed: bool,
    table: BlockHashTable,
    table_updates: TableUpdates,
    same_frame_table: SameFrameTable,
    previous_block_hashes: Vec<u32>,
    new_block_hashes: Vec<u32>,
    tile_block_hashes: Vec<u32>,
    tile_block_in_table: Vec<bool>,
    tile_pushes_this_frame: Vec<(usize, usize)>,
    /// 타일마다 직전 장의 제안에 타일 기억 복사가 있었나
    tile_found_in_memory: Vec<bool>,
    scan_memo: Vec<ScanMemo>,
    scan_order: [u8; 64],
}

impl StructureSearch {
    pub(crate) fn new(width: usize, height: usize) -> StructureSearch {
        let geometry = StructureGeometry::new(width, height);
        let blocks = geometry.blocks_wide * geometry.blocks_high;
        let positions = blocks.max(TILE_MEMORY_SLOTS * 64);
        let position_bits = (usize::BITS - (positions - 1).leading_zeros()).max(19);
        StructureSearch {
            geometry,
            model: StructureModel::new(),
            frame: geometry.empty_frame().expect("encoder structure frame fits in memory"),
            proposals: vec![BlockProposal::default(); blocks],
            original: vec![0; width * height],
            tile_memory: TileMemory::new(),
            changed: vec![false; blocks],
            changed_blocks: Vec::new(),
            flat: vec![false; blocks],
            previous_hashed: false,
            table: BlockHashTable::new(position_bits),
            table_updates: TableUpdates::new(),
            same_frame_table: SameFrameTable { bucket_bits: 6, entries: Vec::new(), filter: Vec::new() },
            previous_block_hashes: vec![0; blocks],
            new_block_hashes: vec![0; blocks],
            tile_block_hashes: Vec::new(),
            tile_block_in_table: Vec::new(),
            tile_pushes_this_frame: Vec::new(),
            tile_found_in_memory: Vec::new(),
            scan_memo: Vec::new(),
            scan_order: nearest_first_scan_order(),
        }
    }

    /// `picture` 는 원본(0x00RRGGBB). 직전에 보낸 장의 원본과 견줘 바뀐 블록마다 채우기 · 복사 후보를 낸다. 바뀐 블록이 없으면 `false`.
    /// 이 뒤로 `frame_mut` 의 블록 명령 · MB 방식은 비어 있다(모두 그대로) — 방식 결정이 채운다.
    pub(crate) fn propose(&mut self, picture: &[u32], threads: &EncoderThreads) -> bool {
        if !self.previous_hashed {
            self.hash_whole_previous(threads);
            self.previous_hashed = true;
        }
        self.find_changed_blocks(picture, threads);
        self.frame.push_tile.fill(false);
        self.frame.ops.fill(BlockOp::Skip);
        self.frame.transform_macroblocks.fill(false);
        self.frame.context_vectors.fill((0, 0));
        if self.changed_blocks.is_empty() {
            self.proposals.fill(BlockProposal::default());
            return false;
        }
        self.push_changing_tiles(threads);
        self.same_frame_table.rebuild(&self.changed_blocks, &self.new_block_hashes);
        self.propose_blocks(picture, threads);
        self.note_tiles_found_in_memory();
        self.copy_changed_blocks_to_original(picture, threads);
        self.table_updates.clear();
        for &k in &self.changed_blocks {
            self.table_updates.push(self.previous_block_hashes[k as usize], k, true);
        }
        for &k in &self.changed_blocks {
            let k = k as usize;
            self.table_updates.push(self.new_block_hashes[k], k as u32, false);
            self.previous_block_hashes[k] = self.new_block_hashes[k];
        }
        self.table.apply(&self.table_updates, threads);
        self.table.rebuild_filter_when_stale();
        true
    }

    pub(crate) fn proposals(&self) -> &[BlockProposal] {
        &self.proposals
    }

    /// 비트 추정은 장 시작 때의 적응 확률로 한다.
    pub(crate) fn model(&self) -> &StructureModel {
        &self.model
    }

    pub(crate) fn frame(&self) -> &StructureFrame {
        &self.frame
    }

    pub(crate) fn frame_mut(&mut self) -> &mut StructureFrame {
        &mut self.frame
    }

    /// 방식 결정이 채운 명령을 쓴다.
    pub(crate) fn write(&mut self, out: &mut Vec<u8>) {
        let mut encoder = RangeEncoder::new(std::mem::take(out));
        let corrupt = code_structure_frame(&mut encoder, &mut self.model, &self.geometry, &mut self.frame);
        debug_assert!(!corrupt);
        *out = encoder.finish();
    }

    /// 초기화 뒤 첫 장: 직전 화면(초기화 때의 원본) 격자 블록을 모두 표에 올린다.
    fn hash_whole_previous(&mut self, threads: &EncoderThreads) {
        let StructureGeometry { width, blocks_wide, .. } = self.geometry;
        let original = &self.original;
        let rows: Vec<Mutex<&mut [u32]>> = self.previous_block_hashes.chunks_mut(blocks_wide).map(Mutex::new).collect();
        threads.run(rows.len(), &|by| {
            let mut hashes = rows[by].lock().unwrap_or_else(|e| e.into_inner());
            for (bx, hash) in hashes.iter_mut().enumerate() {
                *hash = block_hash(original, width, bx * 8, by * 8);
            }
        });
        self.table_updates.clear();
        for (k, &hash) in self.previous_block_hashes.iter().enumerate() {
            self.table_updates.push(hash, k as u32, false);
        }
        self.table.apply(&self.table_updates, threads);
    }

    /// 블록 줄마다: 원본끼리 견줘 바뀐 블록을 찾고, 바뀐 블록의 단색 여부와 해시를 구한다.
    fn find_changed_blocks(&mut self, picture: &[u32], threads: &EncoderThreads) {
        let StructureGeometry { width, blocks_wide, .. } = self.geometry;
        let original = &self.original;
        let rows: Vec<Mutex<(&mut [bool], (&mut [bool], &mut [u32]))>> = self
            .changed
            .chunks_mut(blocks_wide)
            .zip(self.flat.chunks_mut(blocks_wide).zip(self.new_block_hashes.chunks_mut(blocks_wide)))
            .map(Mutex::new)
            .collect();
        threads.run(rows.len(), &|by| {
            let mut guard = rows[by].lock().unwrap_or_else(|e| e.into_inner());
            let (changed, (flat, hashes)) = &mut *guard;
            changed.fill(false);
            for y in by * 8..by * 8 + 8 {
                let (now, before) = (&picture[y * width..(y + 1) * width], &original[y * width..(y + 1) * width]);
                if now == before {
                    continue;
                }
                for (bx, changed) in changed.iter_mut().enumerate() {
                    if !*changed {
                        *changed = !same_pixels(&now[bx * 8..bx * 8 + 8], &before[bx * 8..bx * 8 + 8]);
                    }
                }
            }
            for bx in 0..blocks_wide {
                if changed[bx] {
                    flat[bx] = is_flat(picture, width, bx * 8, by * 8);
                    hashes[bx] = block_hash(picture, width, bx * 8, by * 8);
                }
            }
        });
        self.changed_blocks.clear();
        self.changed_blocks.extend(self.changed.iter().enumerate().filter(|(_, &c)| c).map(|(k, _)| k as u32));
    }

    /// 블록 절반 이상이 바뀌는 타일은 바뀌기 전 내용(직전 원본)을 타일 기억에 넣고, 그 블록들을 표에 올린다.
    fn push_changing_tiles(&mut self, threads: &EncoderThreads) {
        let StructureGeometry { width, height, blocks_wide, blocks_high } = self.geometry;
        let tiles_wide = self.geometry.tiles_wide();
        self.table_updates.clear();
        self.tile_pushes_this_frame.clear();
        for tile in 0..self.frame.push_tile.len() {
            let (bx0, by0) = (tile % tiles_wide * 8, tile / tiles_wide * 8);
            let (bx1, by1) = ((bx0 + 8).min(blocks_wide), (by0 + 8).min(blocks_high));
            let total = (bx1 - bx0) * (by1 - by0);
            let changed: usize = (by0..by1).map(|by| self.changed[by * blocks_wide + bx0..by * blocks_wide + bx1].iter().filter(|&&c| c).count()).sum();
            let reused = self.tile_found_in_memory.get(tile).copied().unwrap_or(false);
            if changed == 0 || (changed * 100 < total * TILE_PUSH_CHANGED_PERCENT && !reused) {
                continue;
            }
            self.frame.push_tile[tile] = true;
            let slot = self.tile_memory.claim_next_slot().expect("encoder tile memory");
            self.tile_pushes_this_frame.push((tile, slot));
            if self.tile_block_hashes.len() < (slot + 1) * 64 {
                self.tile_block_hashes.resize((slot + 1) * 64, 0);
                self.tile_block_in_table.resize((slot + 1) * 64, false);
            }
            // 타일 안 격자 블록 64개 = 화면 격자 블록 — 직전 화면 해시를 그대로 쓴다
            for i in 0..64 {
                let index = slot * 64 + i;
                let entry_position = TILE_ENTRY_BIT | index as u32;
                if self.tile_block_in_table[index] {
                    self.table_updates.push(self.tile_block_hashes[index], entry_position, true);
                }
                let (bx, by) = (bx0 + i % 8, by0 + i / 8);
                let inside = bx < blocks_wide && by < blocks_high;
                self.tile_block_in_table[index] = inside;
                if inside {
                    let hash = self.previous_block_hashes[by * blocks_wide + bx];
                    self.tile_block_hashes[index] = hash;
                    self.table_updates.push(hash, entry_position, false);
                }
            }
        }
        if self.tile_pushes_this_frame.is_empty() {
            return;
        }
        self.table.apply(&self.table_updates, threads);
        store_pushed_tiles(&mut self.tile_memory, &self.tile_pushes_this_frame, &self.original, width, height, &|jobs, work| threads.run(jobs, work));
    }

    fn propose_blocks(&mut self, picture: &[u32], threads: &EncoderThreads) {
        let inputs = BlockDecisionInputs {
            geometry: self.geometry,
            picture,
            previous: &self.original,
            tile_memory: &self.tile_memory,
            table: &self.table,
            same_frame_table: &self.same_frame_table,
            changed: &self.changed,
            flat: &self.flat,
            scan_order: &self.scan_order,
        };
        let band_blocks = DECISION_BAND_BLOCK_ROWS * self.geometry.blocks_wide;
        self.scan_memo.resize(self.proposals.len(), ScanMemo::NotScanned);
        let bands: Vec<Mutex<(&mut [BlockProposal], &mut [ScanMemo])>> =
            self.proposals.chunks_mut(band_blocks).zip(self.scan_memo.chunks_mut(band_blocks)).map(Mutex::new).collect();
        let decide = |band: usize, start: RecentVectors, first_time: bool| -> RecentVectors {
            let mut guard = bands[band].lock().unwrap_or_else(|e| e.into_inner());
            let (proposals, memo) = &mut *guard;
            if first_time {
                memo.fill(ScanMemo::NotScanned);
            }
            inputs.propose_band(band * band_blocks, proposals, memo, start)
        };
        let frame_start = RecentVectors { vectors: self.model.recent_vectors, count: self.model.recent_vector_count };
        let first_band_end = decide(0, frame_start, true);
        if threads.count() == 1 || bands.len() < 3 {
            (1..bands.len()).fold(first_band_end, |incoming, band| decide(band, incoming, true));
            return;
        }
        // 직전 벡터는 띠를 건너 이어지므로 원래는 띠를 차례로 정해야 한다. 나머지 띠를 "첫 띠의 끝 상태로 시작한다" 고 짐작해 동시에 정하고,
        // 차례로 훑으며 짐작이 실제로 들어올 상태와 다른 띠만 다시 정한다 — 결과는 늘 차례로 정한 것과 같다(스레드 수와 무관).
        // 스크롤 · 영상은 띠 끝 상태가 거의 늘 같아 대부분 그대로 쓴다
        let guessed_ends: Vec<Mutex<RecentVectors>> = (0..bands.len()).map(|_| Mutex::new(first_band_end)).collect();
        threads.run(bands.len() - 1, &|i| {
            let end = decide(i + 1, first_band_end, true);
            *guessed_ends[i + 1].lock().unwrap_or_else(|e| e.into_inner()) = end;
        });
        let mut incoming = first_band_end;
        for band in 1..bands.len() {
            incoming = if incoming == first_band_end {
                *guessed_ends[band].lock().unwrap_or_else(|e| e.into_inner())
            } else {
                decide(band, incoming, false)
            };
        }
    }

    fn note_tiles_found_in_memory(&mut self) {
        let (blocks_wide, tiles_wide) = (self.geometry.blocks_wide, self.geometry.tiles_wide());
        self.tile_found_in_memory.clear();
        self.tile_found_in_memory.resize(self.frame.push_tile.len(), false);
        for &k in &self.changed_blocks {
            let k = k as usize;
            if self.proposals[k].copy.is_some_and(|v| v.source >= SOURCE_TILE_MEMORY) {
                self.tile_found_in_memory[k / blocks_wide / SUPERBLOCK_BLOCKS * tiles_wide + k % blocks_wide / SUPERBLOCK_BLOCKS] = true;
            }
        }
    }

    /// 다음 장의 "직전 원본" — 바뀐 블록만 옮긴다(줄에서 이어진 바뀐 블록은 한 번에).
    fn copy_changed_blocks_to_original(&mut self, picture: &[u32], threads: &EncoderThreads) {
        let StructureGeometry { width, blocks_wide, .. } = self.geometry;
        let changed = &self.changed;
        let rows: Vec<Mutex<&mut [u32]>> = self.original.chunks_mut(width * 8).map(Mutex::new).collect();
        threads.run(rows.len(), &|by| {
            let row_changed = &changed[by * blocks_wide..(by + 1) * blocks_wide];
            if !row_changed.contains(&true) {
                return;
            }
            let mut original = rows[by].lock().unwrap_or_else(|e| e.into_inner());
            for_each_run(row_changed, |bx, run| {
                for row in 0..8 {
                    let at = row * width + bx * 8;
                    original[at..at + run * 8].copy_from_slice(&picture[(by * 8 + row) * width + bx * 8..][..run * 8]);
                }
            });
        });
    }
}

/// 복사 벡터들(래스터 순서) 가운데 직전 화면 복사에 가장 많이 쓴 벡터(dx, dy) 최대 넷, 많은 순(같으면 먼저 나온 순).
/// 변환층이 움직임 탐색의 출발점으로 쓴다.
pub(crate) fn frequent_motion_vectors(copies: impl Iterator<Item = CopyVector>) -> Vec<(i32, i32)> {
    tally_copy_vectors(copies, |v| v.source == SOURCE_PREVIOUS).into_iter().take(4).map(|t| (t.0.dx, t.0.dy)).collect()
}

/// 복사 벡터별 쓰인 횟수, 많은 순(같으면 래스터 순서로 먼저 나온 순). 서로 다른 벡터는 `MOTION_VECTOR_TALLY_LIMIT` 개까지만 센다
/// (그 뒤에 처음 나온 벡터는 버린다 — 많이 쓰인 벡터는 대개 일찍 나온다).
fn tally_copy_vectors(vectors: impl Iterator<Item = CopyVector>, counted: impl Fn(CopyVector) -> bool) -> Vec<(CopyVector, u32)> {
    let mut tally: Vec<(CopyVector, u32)> = Vec::with_capacity(MOTION_VECTOR_TALLY_LIMIT);
    let mut last: Option<usize> = None;
    for v in vectors {
        if !counted(v) {
            continue;
        }
        // 스크롤 · 창 끌기는 같은 벡터가 줄줄이 이어진다 — 바로 앞 것부터 본다
        let found = last.filter(|&i| tally[i].0 == v).or_else(|| tally.iter().position(|t| t.0 == v));
        last = match found {
            Some(i) => {
                tally[i].1 += 1;
                Some(i)
            }
            None if tally.len() < MOTION_VECTOR_TALLY_LIMIT => {
                tally.push((v, 1));
                Some(tally.len() - 1)
            }
            None => None,
        };
    }
    // 안정 정렬이라 같은 횟수는 먼저 나온 순서를 지킨다
    tally.sort_by_key(|t| std::cmp::Reverse(t.1));
    tally
}

#[inline]
fn same_pixels(a: &[u32], b: &[u32]) -> bool {
    a.iter().zip(b).fold(0, |acc, (p, q)| acc | (p ^ q)) == 0
}

#[inline]
fn same_block(a: &[u32], a_start: usize, a_stride: usize, b: &[u32], b_start: usize, b_stride: usize) -> bool {
    (0..8).all(|row| same_pixels(&a[a_start + row * a_stride..][..8], &b[b_start + row * b_stride..][..8]))
}

fn is_flat(picture: &[u32], width: usize, x: usize, y: usize) -> bool {
    let color = picture[y * width + x];
    (0..8).all(|row| picture[(y + row) * width + x..][..8].iter().all(|&v| v == color))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(x: usize, y: usize, seed: u32) -> u32 {
        let n = (x as u32).wrapping_mul(374761393) ^ (y as u32).wrapping_mul(668265263) ^ seed.wrapping_mul(2246822519);
        // 글자처럼 같은 색이 이어지도록 거칠게 — 단색 블록 · 반복 블록 · 고유 블록이 섞인다
        if (n >> 13) % 3 == 0 {
            0xf0f0f0
        } else {
            (n.wrapping_mul(1274126177) >> 8) & 0x30_3030
        }
    }

    /// 윗부분은 프레임마다 3줄씩 올라가는 스크롤, 아래 왼쪽은 오른쪽으로 끌리는 창, 나머지는 장마다 새 내용(잡음) 조각.
    fn scene(width: usize, height: usize, frame: usize) -> Vec<u32> {
        let mut out = vec![0u32; width * height];
        for y in 0..height {
            for x in 0..width {
                out[y * width + x] = if y < height / 2 {
                    texture(x, y + 3 * frame, 1)
                } else if x < width / 2 {
                    texture((x + width - 5 * frame) % width, y, 2)
                } else if (x / 24 + y / 24 + frame) % 4 == 0 {
                    texture(x, y, 100 + frame as u32)
                } else {
                    texture(x, y, 3)
                };
            }
        }
        out
    }

    /// 제안을 무손실 명령으로(복사 > 채우기 > 화소) 정하고 쓴다 — 방식 결정 없이 구조층만 시험한다.
    fn propose_and_write(search: &mut StructureSearch, picture: &[u32], threads: &EncoderThreads, out: &mut Vec<u8>) -> StructureFrame {
        out.clear();
        if !search.propose(picture, threads) {
            return search.frame().clone();
        }
        let ops: Vec<BlockOp> = search
            .proposals()
            .iter()
            .map(|p| match p {
                BlockProposal { changed: false, .. } => BlockOp::Skip,
                BlockProposal { copy: Some(v), .. } => BlockOp::Copy(*v),
                BlockProposal { fill: Some(color), .. } => BlockOp::Fill(*color),
                _ => BlockOp::Code,
            })
            .collect();
        search.frame_mut().ops.copy_from_slice(&ops);
        search.write(out);
        search.frame().clone()
    }

    fn fill_coded_blocks(canvas: &mut [u32], picture: &[u32], width: usize, coded: &[bool]) {
        let blocks_wide = width / 8;
        for (k, _) in coded.iter().enumerate().filter(|(_, &c)| c) {
            let (x, y) = (k % blocks_wide * 8, k / blocks_wide * 8);
            for row in 0..8 {
                let at = (y + row) * width + x;
                canvas[at..at + 8].copy_from_slice(&picture[at..at + 8]);
            }
        }
    }

    #[test]
    fn structure_search_bytes_and_row_split_reconstruction_do_not_depend_on_thread_count() {
        let (width, height) = (512, 320);
        let one = EncoderThreads::new(1);
        let eight = EncoderThreads::new(8);
        let (mut search_one, mut search_eight) = (StructureSearch::new(width, height), StructureSearch::new(width, height));
        let (mut sequential, mut by_rows) = (StructureReconstruction::new(width, height).unwrap(), StructureReconstruction::new(width, height).unwrap());
        let (mut canvas_sequential, mut canvas_by_rows) = (vec![0u32; width * height], vec![0u32; width * height]);
        let (mut coded_sequential, mut coded_by_rows) = (Vec::new(), Vec::new());
        let (mut bytes_one, mut bytes_eight) = (Vec::new(), Vec::new());
        let mut pushes = 0;
        for frame in 0..12 {
            let picture = scene(width, height, frame);
            let ops = propose_and_write(&mut search_one, &picture, &one, &mut bytes_one);
            propose_and_write(&mut search_eight, &picture, &eight, &mut bytes_eight);
            assert!(bytes_one == bytes_eight, "frame {frame}: 1 and 8 threads wrote different structure bytes");
            pushes += ops.push_tile.iter().filter(|&&p| p).count();
            let before = canvas_sequential.clone();
            sequential.apply(&ops, &mut canvas_sequential, &mut coded_sequential).unwrap();
            by_rows.begin_frame(&canvas_by_rows, &|jobs, work| eight.run(jobs, work));
            by_rows.apply_by_rows(&ops, &mut canvas_by_rows, &mut coded_by_rows, &|jobs, work| eight.run(jobs, work)).unwrap();
            assert!(canvas_sequential == canvas_by_rows && coded_sequential == coded_by_rows, "frame {frame}: row split changed the result");
            assert!(sequential.previous_canvas() == &before[..], "frame {frame}: the kept previous picture is not the frame start");
            assert_eq!(by_rows.tile_memory_slots(), pushes.min(TILE_MEMORY_SLOTS), "tile memory grows only with pushes");
            for (canvas, coded, reconstruction) in [(&mut canvas_sequential, &coded_sequential, &mut sequential), (&mut canvas_by_rows, &coded_by_rows, &mut by_rows)] {
                fill_coded_blocks(canvas, &picture, width, coded);
                reconstruction.finish(canvas);
                assert!(*canvas == picture, "frame {frame}: lossless structure + coded blocks must rebuild the picture");
            }
        }
        assert!(pushes > 0, "the scene must exercise the tile memory");
    }

    #[test]
    fn structure_search_frequent_motion_vectors_lead_with_the_scroll() {
        let (width, height) = (256, 192);
        let threads = EncoderThreads::new(2);
        let mut search = StructureSearch::new(width, height);
        let mut bytes = Vec::new();
        for frame in 0..2 {
            propose_and_write(&mut search, &scene(width, height, frame), &threads, &mut bytes);
        }
        propose_and_write(&mut search, &scene(width, height, 2), &threads, &mut bytes);
        let vectors = frequent_motion_vectors(search.proposals().iter().filter_map(|p| p.copy));
        assert_eq!(vectors.first(), Some(&(0, 3)), "{vectors:?}");
        assert!(vectors.contains(&(-5, 0)), "the dragged window: {vectors:?}");
        assert!(vectors.len() <= 4);
    }
}
