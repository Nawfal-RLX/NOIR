import { describe, expect, it } from 'vitest';
import { detectPlatform, stampPlatform } from '@/services/platform';

// The user agents are the ones the three web engines report: WebView2 (Chromium) on Windows,
// WebKitGTK on Linux, WKWebView on macOS.
const WEBVIEW2 =
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0';
const WEBKITGTK = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15';
const WKWEBVIEW = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15';
const CHROMIUM_LINUX = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';

describe('detectPlatform', () => {
  it('knows the three engines by their user agent', () => {
    expect(detectPlatform({ userAgent: WEBVIEW2 })).toBe('windows');
    expect(detectPlatform({ userAgent: WEBKITGTK })).toBe('linux');
    expect(detectPlatform({ userAgent: WKWEBVIEW })).toBe('mac');
    expect(detectPlatform({ userAgent: CHROMIUM_LINUX })).toBe('linux');
  });

  it('prefers the browser\'s platform hint when it has one', () => {
    expect(detectPlatform({ userAgent: '', userAgentData: { platform: 'Windows' } })).toBe('windows');
    expect(detectPlatform({ userAgent: '', userAgentData: { platform: 'macOS' } })).toBe('mac');
    expect(detectPlatform({ userAgent: '', userAgentData: { platform: 'Linux' } })).toBe('linux');
  });

  it('does not take Linux for Windows (or the other way round) because of a stray word', () => {
    expect(detectPlatform({ userAgent: 'Mozilla/5.0 (X11; Linux x86_64) Gecko/20100101 Firefox/133.0 Windowsill/1.0' })).toBe('linux');
    expect(detectPlatform({ userAgent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) Linux-Compatible/1.0' })).toBe('windows');
  });

  it('says "other" for anything it does not recognise', () => {
    expect(detectPlatform({ userAgent: 'curl/8.5' })).toBe('other');
    expect(detectPlatform({})).toBe('other');
  });
});

describe('stampPlatform', () => {
  it('writes the platform on the root element', () => {
    const root = { dataset: {} as DOMStringMap };
    expect(stampPlatform(root, { userAgent: WEBVIEW2 })).toBe('windows');
    expect(root.dataset.platform).toBe('windows');
  });

  it('keeps a value that is already there, so a test can pin the platform', () => {
    const root = { dataset: { platform: 'windows' } as DOMStringMap };
    expect(stampPlatform(root, { userAgent: WEBKITGTK })).toBe('windows');
    expect(root.dataset.platform).toBe('windows');
  });
});
