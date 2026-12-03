/**
 * 统一 SVG 图标库：24×24 viewBox，使用 currentColor 着色。
 * 全部矢量路径，不用 emoji。
 */

export const ICON_PATHS: Record<string, string> = {
  // 天气
  sun: `<circle cx="12" cy="12" r="4.4" fill="currentColor"/><g stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M12 2.5v2.4M12 19.1v2.4M2.5 12h2.4M19.1 12h2.4M5 5l1.7 1.7M17.3 17.3L19 19M19 5l-1.7 1.7M6.7 17.3L5 19"/></g>`,
  cloud: `<path d="M7 18.5a4.3 4.3 0 0 1-.6-8.55A5.8 5.8 0 0 1 17.6 9.9a4.3 4.3 0 0 1-.6 8.6z" fill="currentColor"/>`,
  rain: `<path d="M6.8 16.2a3.9 3.9 0 0 1-.55-7.75A5.3 5.3 0 0 1 16.5 8.2a3.9 3.9 0 0 1-.55 8z" fill="currentColor"/><g stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M8.5 18.5l-1 2.8M12.5 18.5l-1 2.8M16.5 18.5l-1 2.8"/></g>`,
  snow: `<path d="M6.8 15.8a3.9 3.9 0 0 1-.55-7.75A5.3 5.3 0 0 1 16.5 7.8a3.9 3.9 0 0 1-.55 8z" fill="currentColor"/><circle cx="8.5" cy="19.5" r="1.3" fill="currentColor"/><circle cx="12.5" cy="20.5" r="1.3" fill="currentColor"/><circle cx="16.5" cy="19.5" r="1.3" fill="currentColor"/>`,
  fog: `<path d="M6.8 14.2a3.9 3.9 0 0 1-.55-7.75A5.3 5.3 0 0 1 16.5 6.2a3.9 3.9 0 0 1-.55 8z" fill="currentColor"/><g stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M6 17.5h12M8 20.5h8"/></g>`,
  thunder: `<path d="M6.8 15a3.9 3.9 0 0 1-.55-7.75A5.3 5.3 0 0 1 16.5 7a3.9 3.9 0 0 1-.55 8z" fill="currentColor"/><path d="M12.8 14.5l-3.3 4.5h2.1l-1.3 4.2 4.2-5.2h-2.1l1.6-3.5z" fill="currentColor"/>`,
  // 剪贴板嗅探类型
  code: `<g stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" fill="none"><path d="M8.5 7 4 12l4.5 5M15.5 7 20 12l-4.5 5"/></g>`,
  url: `<g stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round"><path d="M10 14a4 4 0 0 1 0-5.6l3-3a4 4 0 0 1 5.6 5.6l-1.6 1.6"/><path d="M14 10a4 4 0 0 1 0 5.6l-3 3a4 4 0 0 1-5.6-5.6l1.6-1.6"/></g>`,
  ip: `<g stroke="currentColor" stroke-width="1.8" fill="none"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.8 2.6 4.2 5.6 4.2 9s-1.4 6.4-4.2 9c-2.8-2.6-4.2-5.6-4.2-9s1.4-6.4 4.2-9z"/></g>`,
  email: `<g stroke="currentColor" stroke-width="1.8" fill="none"><rect x="3" y="5.5" width="18" height="13" rx="2"/><path d="m3.5 7 8.5 6 8.5-6"/></g>`,
  color: `<path d="M12 3.5S6 10.2 6 14a6 6 0 0 0 12 0c0-3.8-6-10.5-6-10.5z" fill="currentColor"/>`,
  json: `<g stroke="currentColor" stroke-width="1.8" fill="none" stroke-linecap="round"><path d="M9.5 4c-2 0-2.5 1-2.5 2.5v2c0 1.5-.7 2.7-2.2 3.5 1.5.8 2.2 2 2.2 3.5v2C7 19 7.5 20 9.5 20M14.5 4c2 0 2.5 1 2.5 2.5v2c0 1.5.7 2.7 2.2 3.5-1.5.8-2.2 2-2.2 3.5v2c0 1.5-.5 2.5-2.5 2.5"/></g>`,
  error: `<path d="M12 3.5a1.4 1.4 0 0 1 1.2.7l8.3 14.2a1.4 1.4 0 0 1-1.2 2.1H3.7a1.4 1.4 0 0 1-1.2-2.1L10.8 4.2A1.4 1.4 0 0 1 12 3.5z" fill="currentColor"/><path d="M12 9.2v4.6" stroke="#1a1a24" stroke-width="2" stroke-linecap="round"/><circle cx="12" cy="16.8" r="1.2" fill="#1a1a24"/>`,
  text: `<g stroke="currentColor" stroke-width="1.8" fill="none" stroke-linecap="round"><rect x="4.5" y="3.5" width="15" height="17" rx="2"/><path d="M8 8.5h8M8 12h8M8 15.5h5"/></g>`,
  warn: `<path d="M12 3.5a1.4 1.4 0 0 1 1.2.7l8.3 14.2a1.4 1.4 0 0 1-1.2 2.1H3.7a1.4 1.4 0 0 1-1.2-2.1L10.8 4.2A1.4 1.4 0 0 1 12 3.5z" fill="currentColor"/><path d="M12 9.2v4.6" stroke="#1a1a24" stroke-width="2" stroke-linecap="round"/><circle cx="12" cy="16.8" r="1.2" fill="#1a1a24"/>`,
  // 番茄钟状态
  timer: `<g fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><circle cx="12" cy="13" r="7.5"/><path d="M12 13V9M9.5 3h5"/></g>`,
  coffee: `<g fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M4.5 9.5h12v6a4.5 4.5 0 0 1-4.5 4.5H9a4.5 4.5 0 0 1-4.5-4.5z"/><path d="M16.5 10.5h1.8a2.7 2.7 0 0 1 0 5.4h-1.8M8 5.5v-2M12 5.5v-2"/></g>`,
  pause: `<g fill="currentColor"><rect x="7" y="5.5" width="3.6" height="13" rx="1.2"/><rect x="13.4" y="5.5" width="3.6" height="13" rx="1.2"/></g>`,
  battery: `<g fill="none" stroke="currentColor" stroke-width="1.8"><rect x="2.5" y="8" width="16" height="9" rx="2"/><path d="M21.5 11v3" stroke-linecap="round"/></g><rect x="5" y="10.5" width="9" height="4" rx="1" fill="currentColor"/>`,
  "battery-charging": `<g fill="none" stroke="currentColor" stroke-width="1.8"><rect x="2.5" y="8" width="16" height="9" rx="2"/><path d="M21.5 11v3" stroke-linecap="round"/></g><path d="M12.6 8.8 9.2 12.9h2.5l-.8 3.3 3.4-4.1h-2.5z" fill="currentColor"/>`,
  mouse: `<g fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><rect x="7.5" y="3" width="9" height="18" rx="4.5"/><path d="M12 6.5v3"/></g>`,
  keyboard: `<g fill="none" stroke="currentColor" stroke-width="1.8"><rect x="2.5" y="7" width="19" height="10" rx="2"/></g><g stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M6.2 10.6h.01M9.2 10.6h.01M12.2 10.6h.01M15.2 10.6h.01M18.2 10.6h.01M6.2 13.8h.01M18.2 13.8h.01M9.8 13.8h4.4"/></g>`,
  headset: `<g fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M4.5 13.5a7.5 7.5 0 0 1 15 0"/></g><g fill="currentColor"><rect x="3" y="12.5" width="3.8" height="6.5" rx="1.8"/><rect x="17.2" y="12.5" width="3.8" height="6.5" rx="1.8"/></g>`,
  bluetooth: `<path d="M7 8.4 17 16.6 11.8 20.8V3.2L17 7.4 7 15.6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>`,
};

/** WMO 天气代码 → 图标键名 */
export function wmoKind(code: number): string {
  if (code === 0) return "sun";
  if (code <= 3) return "cloud";
  if (code <= 48) return "fog";
  if (code <= 57) return "rain";
  if (code <= 67) return "rain";
  if (code <= 77) return "snow";
  if (code <= 82) return "rain";
  if (code <= 86) return "snow";
  return "thunder";
}
