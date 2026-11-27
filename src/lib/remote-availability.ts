// 원격 데스크톱 기능의 노출 조건(DOCS/remote-desktop-design.md §12.2).
//
// 세 OS 호스트(Windows·macOS·GNOME Wayland)가 다 될 때까지 릴리스 빌드에는 드러내지 않는다 — Windows 전용
// 1차안이 거절된 전례가 있다. 타이틀바 버튼·설정 범주·승인 모달이 전부 이 함수 하나를 본다: 공개할 때
// 여기 한 줄만 바꾼다.
export function isRemoteFeatureVisible(): boolean {
  return import.meta.env.DEV;
}
