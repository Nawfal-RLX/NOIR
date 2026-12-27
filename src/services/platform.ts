/**
 * Which operating system the window is running on, known before the first paint.
 *
 * Most of NOIR looks and behaves the same everywhere. A few rules exist because one platform's web
 * engine behaves differently from the others (the Windows scrollbar, below). Those rules are written
 * in CSS as `html[data-platform='windows'] …`, so they cannot reach any other platform, and this
 * module puts the attribute on <html> before the interface is drawn.
 *
 * The page cannot ask the engine (the backend's `platform` is an async call, and the content
 * security policy forbids inline scripts), so the browser's own description is used. WebView2
 * (Windows) reports Windows; WebKitGTK (Linux) reports X11 or Linux.
 */
export type Platform = 'windows' | 'mac' | 'linux' | 'other';

interface NavigatorLike {
  userAgent?: string;
  userAgentData?: { platform?: string };
}

export function detectPlatform(nav: NavigatorLike = typeof navigator === 'undefined' ? {} : navigator): Platform {
  const hint = nav.userAgentData?.platform ?? '';
  const ua = nav.userAgent ?? '';
  if (/^windows/i.test(hint) || /\bWindows\b/.test(ua)) return 'windows';
  if (/^mac/i.test(hint) || /\b(Macintosh|Mac OS X)\b/.test(ua)) return 'mac';
  if (/linux|chrome os/i.test(hint) || /\b(Linux|X11|CrOS)\b/.test(ua)) return 'linux';
  return 'other';
}

/**
 * Writes `data-platform` on <html>. A value that is already there is kept, so a test can pin the
 * platform it wants to look at; it returns the value in force.
 */
export function stampPlatform(root: { dataset: DOMStringMap } = document.documentElement, nav?: NavigatorLike): string {
  if (!root.dataset.platform) root.dataset.platform = detectPlatform(nav);
  return root.dataset.platform;
}
