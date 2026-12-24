"""Monaco 편집기의 아이콘 글꼴(src/assets/fonts/editor-icons.ttf)을 Tabler Icons(MIT)로 만든다. 결과 글꼴을 커밋하고, 빌드 때는 돌리지 않는다.

왜: Monaco 가 싣는 codicon.ttf 는 그림이 CC BY 4.0 이라 이 저장소의 라이선스 규칙(CLAUDE.md 「라이선스」)에 걸린다. vite.config.ts 의
gpvEditorIcons 가 그 파일 대신 이 글꼴을 싣는다. codicon.ttf 에서는 아이콘마다의 크기와 자리(테두리 상자)만 재고 윤곽은 옮기지 않는다.

사용: npm pack @tabler/icons-webfont@3.61.0 && tar xzf tabler-icons-webfont-3.61.0.tgz   (저장소 밖 빈 폴더에서)
      python scripts/make-editor-icons.py <푼 폴더>/package                                (Python 3.12 · fonttools 4.68)
monaco-editor 를 올렸으면 다시 돌린다 — 새 판이 새 아이콘을 쓰면 표에 없다고 멈춘다.
"""
import json, re, shutil, sys
from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont

TABLER_VERSION = "3.61.0"
ROOT = Path(__file__).resolve().parent.parent
MONACO = ROOT / "node_modules/monaco-editor/esm/vs"
OUT = ROOT / "src/assets/fonts/editor-icons.ttf"

# Monaco 아이콘 이름 → Tabler 이름. `f:` 는 채운 글꼴, `+` 는 두 그림을 겹친 것. 같은 자리(코드 포인트)를 쓰는 이름은 하나만 적는다.
# `# ≈` 는 꼭 맞는 짝이 없어 가까운 것으로 대신한 자리다.
ICONS = {
    # 찾기 · 바꾸기
    "close": "x",
    "arrow-up": "arrow-up",
    "arrow-down": "arrow-down",
    "arrow-left": "arrow-left",
    "arrow-right": "arrow-right",
    "case-sensitive": "letter-case",
    "whole-word": "abc+space",  # ≈ 원래는 ab 아래 꺾쇠
    "regex": "regex",
    "preserve-case": "letter-case-upper",
    "replace": "replace",  # ≈ 글자 대신 네모를 맞바꾸는 그림
    "replace-all": "f:replace",  # ≈ 바꾸기와 갈리게 채운 판
    "selection": "align-left",
    "list-filter": "filter-2",
    "search-fuzzy": "zoom-question",  # ≈
    # 접기 · 목록 · 스크롤 단추
    "chevron-up": "chevron-up",
    "chevron-down": "chevron-down",
    "chevron-left": "chevron-left",
    "chevron-right": "chevron-right",
    "triangle-up": "f:caret-up",
    "triangle-down": "f:caret-down",
    "triangle-left": "f:caret-left",
    "triangle-right": "f:caret-right",
    "collapse-all": "copy-minus",
    "expand-all": "copy-plus",
    "check": "check",
    "dash": "minus",
    "more": "f:dots",
    "blank": None,  # 원래도 빈 그림 — 줄 맞춤용 빈칸
    # 비교 화면
    "add": "plus",
    "remove": "minus",
    "discard": "arrow-back-up",
    "fold": "fold",  # ≈ 접는 선이 하나 더 있다
    "unfold": "separator-horizontal",  # ≈
    "map": "map",
    "move": "arrows-move",
    "arrow-swap": "switch-horizontal",
    "git-compare": "git-compare",
    # 상태 · 도구
    "error": "circle-x",
    "warning": "alert-triangle",
    "info": "info-circle",
    "issues": "circle-dot",
    "loading": "loader-2",
    "sync": "refresh",
    "stop-circle": "circle-stop",
    "gear": "settings",
    "tools": "tools",
    "copy": "copy",
    "account": "user-circle",
    "bell-slash": "bell-off",
    "color-mode": "f:contrast",
    "file": "file",
    "folder": "folder",
    "split-horizontal": "layout-columns",
    "split-vertical": "layout-rows",
    "insert": "row-insert-bottom",  # ≈
    "surround-with": "brackets-contain",
    "index-zero": "square-number-0",  # ≈ 괄호 대신 네모
    "keyboard-tab": "arrow-bar-to-right",
    "keyboard-tab-above": "corner-down-right",  # ≈ 끝의 세로줄이 없다
    "keyboard-tab-below": "corner-up-right",  # ≈ 끝의 세로줄이 없다
    "lightbulb": "bulb",
    "lightbulb-autofix": "f:bulb",  # ≈ 별 표시 대신 채운 전구
    "lightbulb-sparkle": "wand",  # ≈
    "sparkle": "sparkles",
    "sparkle-filled": "f:sparkles",
    # 자동 완성 목록의 종류
    "symbol-array": "brackets",
    "symbol-boolean": "toggle-left",
    "symbol-class": "sitemap",
    "symbol-color": "palette",
    "symbol-constant": "math-pi",  # ≈ 원래는 네모 안 등호
    "symbol-enum": "layout-list",  # ≈
    "symbol-enum-member": "f:layout-list",  # ≈ enum 과 짝이 되게 채운 판
    "symbol-event": "bolt",
    "symbol-field": "tag",  # ≈ 원래는 납작한 상자 — 메서드의 상자와 16px 에서 갈리게
    "symbol-file": "file",
    "symbol-interface": "line",
    "symbol-key": "abc",
    "symbol-keyword": "text-caption",  # ≈
    "symbol-method": "cube",
    "symbol-namespace": "braces",
    "symbol-number": "hash",
    "symbol-operator": "plus-minus",
    "symbol-property": "tool",
    "symbol-reference": "file-symlink",
    "symbol-ruler": "ruler-3",
    "symbol-snippet": "square-dashed",
    "symbol-string": "abc",
    "symbol-structure": "template",
    "symbol-type-parameter": "text-recognition",  # ≈ <T> 대신 모서리 안의 T
    "symbol-variable": "variable",
}
PART_SHIFT = {"abc+space": (3, -5)}  # 겹친 그림의 위아래 자리(Tabler 24 눈금)

UPM = 1200  # codicon(300)의 네 배 — 재 온 치수가 정수로 남고 24 눈금 한 칸이 50 이다
REF = UPM // 300
MAX_SIZE = UPM * 14 // 16  # codicon 몇 개는 em 을 꽉 채운다 — 한쪽으로 긴 그림이 옆 아이콘보다 커 보이지 않게 둥근 표시(info · error)와 같은 크기로 묶는다
STROKE = 1.5  # codicon 획(16px 에서 1px)을 24 눈금으로 잰 두께
WEIGHTS = {2.0: "tabler-icons-outline", 1.5: "tabler-icons-300-outline", 1.0: "tabler-icons-200-outline"}


def registered_icons() -> tuple[dict[str, int], dict[str, str]]:
    """(아이콘 이름 → 코드 포인트, `Codicon.<속성>` → 아이콘 이름)"""
    source = "".join((MONACO / "base/common" / n).read_text("utf8") for n in ("codiconsLibrary.js", "codicons.js"))
    code, alias, prop = {}, {}, {}
    for p, icon, other, hex_code in re.findall(r"(\w+):\s*register\('([^']+)',\s*(?:'([^']+)'|(0x[0-9a-f]+))", source):
        prop[p] = icon
        if hex_code:
            code[icon] = int(hex_code, 16)
        else:
            alias[icon] = other
    for icon in alias:
        target = icon
        while target in alias:
            target = alias[target]
        code[icon] = code[target]
    return code, prop


def used_code_points(code: dict[str, int], prop: dict[str, str]) -> dict[int, str]:
    """Monaco 소스가 이름으로 부르는 아이콘 — `Codicon.x` · 문구 속 `$(x)` · 클래스 `codicon-x`. 등록 표에만 있는 수백 개는 화면에 나오지 않는다."""
    used = {}
    for f in MONACO.rglob("*"):
        if f.suffix not in (".js", ".css") or f.name in ("codiconsLibrary.js", "codicons.js"):
            continue
        text = f.read_text("utf8")
        names = [prop.get(p) for p in re.findall(r"\bCodicon\.(\w+)", text)]
        names += re.findall(r"\$\(([a-z][a-z0-9-]*)(?:~[a-z]+)?\)", text) + re.findall(r"codicon-([a-z][a-z0-9-]*)", text)
        used |= {code[n]: n for n in names if n in code}
    return used


def bounds(draw) -> tuple[float, float, float, float]:
    pen = BoundsPen(None)
    draw(pen)
    return pen.bounds


def centered(low: float, high: float, size: float) -> float:
    """원래 아이콘과 가운데를 맞춘 시작 자리 — em 상자 밖으로는 내보내지 않는다(잘려 보인다)."""
    return min(max((low + high - size) / 2, 0), UPM - size)


class Tabler:
    def __init__(self, package: Path, name: str):
        dist = package / "dist"
        self.font = TTFont(dist / "fonts" / f"{name}.ttf")
        self.glyphs, self.cmap = self.font.getGlyphSet(), self.font.getBestCmap()
        css = (dist / f"{name}.css").read_text("utf8")
        self.code = {n: int(h, 16) for n, h in re.findall(r"\.ti-([a-z0-9-]+):before\s*\{\s*content:\s*\"\\([0-9a-f]+)\"", css)}

    def draw(self, icon: str, pen) -> None:
        parts = icon.split("+")
        for part, dy in zip(parts, PART_SHIFT.get(icon, [0] * len(parts)), strict=True):
            # Tabler 는 em 1000 에 기준선이 바닥에서 100 위다 → 바닥을 0 으로, 24 눈금 한 칸을 50 으로.
            self.glyphs[self.cmap[self.code[part]]].draw(TransformPen(pen, (1.2, 0, 0, 1.2, 0, 120 + dy * 50)))


def main(package: Path) -> None:
    version = json.loads((package / "package.json").read_text("utf8"))["version"]
    assert version == TABLER_VERSION, f"Tabler {version} — 표는 {TABLER_VERSION} 으로 맞췄다"
    code, prop = registered_icons()
    used = used_code_points(code, prop)
    table = {code[icon]: (icon, tabler) for icon, tabler in ICONS.items()}
    assert len(table) == len(ICONS), "같은 코드 포인트를 두 번 적었다"
    missing, extra = {used[c] for c in used.keys() - table.keys()}, {table[c][0] for c in table.keys() - used.keys()}
    assert not missing and not extra, f"표에 없는 아이콘 {sorted(missing)} · Monaco 가 쓰지 않는 아이콘 {sorted(extra)}"

    codicon = TTFont(MONACO / "base/browser/ui/codicons/codicon/codicon.ttf")
    ref_glyphs, ref_cmap = codicon.getGlyphSet(), codicon.getBestCmap()
    outline = {w: Tabler(package, n) for w, n in WEIGHTS.items()}
    filled = Tabler(package, "tabler-icons-filled")

    glyphs = {".notdef": TTGlyphPen(None).glyph()}
    for c, (icon, tabler) in sorted(table.items()):
        pen = TTGlyphPen(None)
        assert ref_glyphs[ref_cmap[c]].width == 300, icon
        if tabler:
            x0, y0, x1, y1 = (v * REF for v in bounds(ref_glyphs[ref_cmap[c]].draw))
            if icon == "loading":  # 원래 그림은 원의 위쪽 반뿐이다 — 돌 때 흔들리지 않게 원 전체의 상자로 맞춘다
                y0 = y1 - (x1 - x0)
            name = tabler.removeprefix("f:")
            sources = [(STROKE, filled)] if tabler != name else outline.items()
            fits = []
            for stroke, source in sources:
                a0, b0, a1, b1 = bounds(lambda p: source.draw(name, p))
                scale = min(max(x1 - x0, y1 - y0), MAX_SIZE) / max(a1 - a0, b1 - b0)
                move = (centered(x0, x1, (a1 - a0) * scale) - a0 * scale, centered(y0, y1, (b1 - b0) * scale) - b0 * scale)
                fits.append((abs(stroke * scale - STROKE), scale, move, source))
            _, scale, move, source = min(fits, key=lambda f: f[0])
            source.draw(name, TransformPen(pen, (scale, 0, 0, scale, *move)))
        glyphs[icon] = pen.glyph()

    hhea, os2 = codicon["hhea"], codicon["OS/2"]
    fb = FontBuilder(UPM, isTTF=True)
    fb.setupGlyphOrder(list(glyphs))
    fb.setupCharacterMap({c: icon for c, (icon, _) in table.items()})
    fb.setupGlyf(glyphs)
    fb.setupHorizontalMetrics({g: (UPM, getattr(glyphs[g], "xMin", 0)) for g in glyphs})
    fb.setupHorizontalHeader(ascent=hhea.ascent * REF, descent=hhea.descent * REF, lineGap=hhea.lineGap * REF)
    fb.setupNameTable({
        "copyright": "Tabler Icons — Copyright (c) 2020-2026 Paweł Kuna",
        "familyName": "Gitpervisor Editor Icons",
        "styleName": "Regular",
        "uniqueFontIdentifier": f"gitpervisor-editor-icons-tabler-{TABLER_VERSION}",
        "fullName": "Gitpervisor Editor Icons",
        "psName": "GitpervisorEditorIcons",
        "version": f"Version {TABLER_VERSION}",
        "licenseDescription": "MIT License",
        "licenseInfoURL": "https://github.com/tabler/tabler-icons/blob/main/LICENSE",
    }, mac=False)
    fb.setupOS2(
        sTypoAscender=os2.sTypoAscender * REF, sTypoDescender=os2.sTypoDescender * REF, sTypoLineGap=os2.sTypoLineGap * REF,
        usWinAscent=os2.usWinAscent * REF, usWinDescent=os2.usWinDescent * REF, fsType=0, fsSelection=os2.fsSelection, version=4,
    )
    fb.setupPost()
    fb.font.recalcTimestamp = False
    made_at = filled.font["head"].modified  # 지금 시각을 넣지 않는다 — 같은 입력이면 같은 바이트가 나오게
    fb.updateHead(created=made_at, modified=made_at)
    OUT.parent.mkdir(parents=True, exist_ok=True)
    fb.save(OUT)
    shutil.copyfile(package / "LICENSE", OUT.with_suffix(".LICENSE.txt"))

    made = TTFont(OUT)
    cmap, shapes = made.getBestCmap(), made.getGlyphSet()
    assert set(cmap) == set(used), "글꼴의 코드 포인트가 Monaco 가 쓰는 것과 다르다"
    boxes = {g: bounds(shapes[g].draw) for g in cmap.values()}
    empty = [g for g, box in boxes.items() if not box]
    assert empty == ["blank"], f"빈 글리프: {empty}"
    outside = [g for g, box in boxes.items() if box and (min(box) < -1 or max(box) > UPM + 1)]  # 1 = 좌표 반올림
    assert not outside, f"em 상자를 벗어난 글리프: {outside}"
    print(f"{OUT}: 아이콘 {len(cmap)}개 · {OUT.stat().st_size}바이트")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
