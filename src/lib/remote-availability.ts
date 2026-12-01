// 원격 데스크톱 기능의 노출 조건(DOCS/remote-desktop-design.md §12.2).
//
// 2026-12-01 사용자 결정으로 릴리스 빌드에도 드러낸다 — macOS · GNOME Wayland 호스트가 아직 없어도 뷰어와 Windows · X11
// 호스트는 쓸 수 있다. 타이틀바 버튼·설정 범주·승인 모달이 전부 이 함수 하나를 본다: 다시 숨길 때 여기 한 줄만 바꾼다.
export function isRemoteFeatureVisible(): boolean {
  return true;
}
