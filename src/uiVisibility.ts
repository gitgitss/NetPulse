import { useEffect, useState } from 'react';

// 页面级「后台轻量」状态：桌面端由后端窗口可见性事件驱动，网页端退化到浏览器标签页可见性。
let hidden = false;
const listeners = new Set<(h: boolean) => void>();

export function isUiHidden(): boolean {
  return hidden;
}

export function setUiHidden(v: boolean): void {
  if (hidden === v) return;
  hidden = v;
  for (const l of Array.from(listeners)) l(v);
}

export function useUiHidden(): boolean {
  const [h, setH] = useState(hidden);
  useEffect(() => {
    const l = (v: boolean) => setH(v);
    listeners.add(l);
    setH(hidden);
    return () => {
      listeners.delete(l);
    };
  }, []);
  return h;
}