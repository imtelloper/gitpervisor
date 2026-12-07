fn main() {
    // 아이콘(icon.ico) 변경 시 빌드 스크립트가 리소스를 다시 임베드하도록 재실행 트리거
    println!("cargo:rerun-if-changed=icons/icon.ico");
    export_updater_config();
    tauri_build::build()
}

/// 업데이트 권한 도우미(src/update_elevated_helper.rs)가 쓰는 공개키 · 식별자를 컴파일 시점 상수로 내보낸다.
/// 플러그인이 런타임에 쓰는 키와 **같은 출처**여야 한다 — tauri-build 처럼 `tauri.conf.json` → 플랫폼 설정 →
/// `TAURI_CONFIG`(tauri CLI 가 `--config` 병합분을 JSON merge patch 로 넘긴다, tauri-build `try_build`) 순으로 합친다.
/// 그래야 시험용 키로 빌드한 시험 판(scripts/update-test/build-test-update.mjs)에서도 두 값이 어긋나지 않고,
/// dev 빌드(`tauri.dev.conf.json`)의 식별자도 Tauri 의 `app_local_data_dir` 과 같은 값이 된다.
fn export_updater_config() {
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    let read = |path: &str| -> serde_json::Value {
        let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path} 읽기 실패: {e}"));
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path} 파싱 실패: {e}"))
    };
    let mut config = read("tauri.conf.json");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let platform = format!("tauri.{target_os}.conf.json");
    println!("cargo:rerun-if-changed={platform}");
    if std::path::Path::new(&platform).exists() {
        merge_patch(&mut config, &read(&platform));
    }
    if let Ok(raw) = std::env::var("TAURI_CONFIG") {
        let patch: serde_json::Value = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("TAURI_CONFIG 파싱 실패: {e}"));
        merge_patch(&mut config, &patch);
    }
    // 빈 값으로 조용히 빌드되면 도우미가 모든 업데이트를 거절하거나(키) 엉뚱한 폴더를 읽는다(식별자) — 여기서 멈춘다.
    let required = |pointer: &str| -> String {
        match config.pointer(pointer).and_then(|v| v.as_str()) {
            Some(s) if !s.trim().is_empty() => s.to_string(),
            _ => panic!("Tauri 설정에 {pointer} 가 없다 — 업데이트 도우미를 빌드할 수 없다"),
        }
    };
    println!("cargo:rustc-env=GPV_UPDATER_PUBKEY={}", required("/plugins/updater/pubkey"));
    println!("cargo:rustc-env=GPV_APP_IDENTIFIER={}", required("/identifier"));
}

/// RFC 7396 JSON merge patch — tauri-build 가 쓰는 `json_patch::merge` 와 같은 규칙(null 은 키 삭제).
fn merge_patch(target: &mut serde_json::Value, patch: &serde_json::Value) {
    let serde_json::Value::Object(patch) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = serde_json::Value::Object(serde_json::Map::new());
    }
    if let serde_json::Value::Object(map) = target {
        for (key, value) in patch {
            if value.is_null() {
                map.remove(key);
            } else {
                merge_patch(map.entry(key.clone()).or_insert(serde_json::Value::Null), value);
            }
        }
    }
}
