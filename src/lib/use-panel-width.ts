import { useEffect, useState } from "react";

/**
 * 드래그로 조절 가능한 패널 폭. localStorage에 영속해 리로드 후에도 유지된다.
 * 반환한 startResize를 패널 우측 가장자리 핸들의 onMouseDown에 연결한다.
 */
export function usePanelWidth(
  storageKey: string,
  initial: number,
  min: number,
  max: number,
  /** 핸들이 패널의 어느 가장자리인지 — "left"면 드래그 방향을 반전한다(우측 패널). */
  side: "left" | "right" = "right",
) {
  const [width, setWidth] = useState(() => {
    const saved = Number(localStorage.getItem(storageKey));
    return saved >= min && saved <= max ? saved : initial;
  });

  useEffect(() => {
    localStorage.setItem(storageKey, String(width));
  }, [storageKey, width]);

  const startResize = (e: React.MouseEvent) => {
    e.preventDefault();
    const startX = e.clientX;
    const startW = width;
    const onMove = (ev: MouseEvent) => {
      const delta = side === "left" ? startX - ev.clientX : ev.clientX - startX;
      setWidth(Math.min(max, Math.max(min, startW + delta)));
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
    };
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  /** 폭을 특정 px로 설정(min/max 클램프) — 핸들 더블클릭 자동맞춤 등에 사용. */
  const resizeTo = (px: number) => setWidth(Math.min(max, Math.max(min, Math.round(px))));

  return { width, startResize, resizeTo };
}

/**
 * 아래쪽에 붙은 서브 패널의 높이 — 핸들이 패널 **위** 가장자리라 위로 끌면 커진다. 최대는 호출부가
 * CSS max-height로 부모 비율에 맞춰 자른다(창 크기를 이 훅이 모른다).
 */
export function usePanelHeight(storageKey: string, initial: number, min: number) {
  const [height, setHeight] = useState(() => {
    const saved = Number(localStorage.getItem(storageKey));
    return saved >= min ? saved : initial;
  });

  useEffect(() => {
    localStorage.setItem(storageKey, String(height));
  }, [storageKey, height]);

  const startResize = (e: React.MouseEvent) => {
    e.preventDefault();
    const startY = e.clientY;
    // 저장값이 CSS max-height보다 크면 화면 높이부터 시작해야 첫 드래그가 헛돌지 않는다.
    const box = (e.currentTarget as HTMLElement).parentElement;
    const startH = box ? box.getBoundingClientRect().height : height;
    const onMove = (ev: MouseEvent) => setHeight(Math.max(min, Math.round(startH + startY - ev.clientY)));
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
    };
    document.body.style.cursor = "row-resize";
    document.body.style.userSelect = "none";
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  return { height, startResize };
}

/**
 * 드래그로 조절 가능한 박스 크기(폭·높이). localStorage에 JSON으로 영속한다.
 *
 * 델타가 `usePanelWidth`와 반대인 이유: 이 훅을 쓰는 팝오버는 **가로 가운데·위 고정**이라
 * 왼쪽·아래로 끌어야 커진다. 가운데 정렬이라 폭은 양쪽으로 함께 늘어난다 — 끈 거리의 2배를 더해야
 * 왼쪽 모서리가 마우스를 따라온다. 최대는 클램프하지 않는다 — 호출부의 인라인 maxWidth/maxHeight가
 * 이미 창 크기로 자른다.
 */
export function useDragSize(
  storageKey: string,
  initial: { w: number; h: number },
  min: { w: number; h: number },
) {
  const [size, setSize] = useState(() => {
    try {
      const saved = JSON.parse(localStorage.getItem(storageKey) ?? "");
      if (saved?.w >= min.w && saved?.h >= min.h)
        return { w: saved.w as number, h: saved.h as number };
    } catch {
      /* 손상 값은 기본으로 */
    }
    return initial;
  });

  useEffect(() => {
    localStorage.setItem(storageKey, JSON.stringify(size));
  }, [storageKey, size]);

  const startResize = (
    e: React.MouseEvent,
    axis: "x" | "y" | "both",
    /** 핸들이 박스의 어느 쪽 가장자리인지 — "right"면 오른쪽으로 끌어야 커진다. */
    edge: "left" | "right" = "left",
  ) => {
    e.preventDefault();
    const startX = e.clientX;
    const startY = e.clientY;
    // 저장값이 호출부의 maxWidth/maxHeight보다 크면(창을 줄였거나 한껏 끌어 둔 뒤) 화면에 보이는 크기에서
    // 시작해야 한다 — 저장값에서 시작하면 그 차이만큼 끌 때까지 박스가 꿈쩍도 안 해 "조절이 안 된다"로 보인다.
    const box = (e.currentTarget as HTMLElement).parentElement?.getBoundingClientRect();
    const start = box ? { w: Math.round(box.width), h: Math.round(box.height) } : size;
    const dir = edge === "left" ? 1 : -1;
    const onMove = (ev: MouseEvent) => {
      const w =
        axis === "y" ? start.w : Math.max(min.w, start.w + 2 * dir * (startX - ev.clientX));
      const h =
        axis === "x" ? start.h : Math.max(min.h, start.h + ev.clientY - startY);
      setSize({ w, h });
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
    };
    document.body.style.cursor =
      axis === "x"
        ? "col-resize"
        : axis === "y"
          ? "row-resize"
          : edge === "left"
            ? "nesw-resize"
            : "nwse-resize";
    document.body.style.userSelect = "none";
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  return { size, startResize };
}

/** 사이드 패널 접힘 상태. localStorage에 영속해 리로드 후에도 유지된다. */
export function usePanelCollapsed(storageKey: string) {
  const [collapsed, setCollapsed] = useState(
    () => localStorage.getItem(storageKey) === "1",
  );
  const toggle = () => {
    const next = !collapsed;
    localStorage.setItem(storageKey, next ? "1" : "0");
    setCollapsed(next);
  };
  return { collapsed, toggle };
}
