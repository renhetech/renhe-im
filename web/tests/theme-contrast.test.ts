import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(__dirname, '..');
const THEME_CSS_PATH = path.join(WEB_ROOT, 'src', 'styles', 'theme.css');
const SRC_DIR = path.join(WEB_ROOT, 'src');
const AVATAR_SVELTE_PATH = path.join(SRC_DIR, 'components', 'Avatar.svelte');
const MESSAGE_BUBBLE_PATH = path.join(SRC_DIR, 'components', 'MessageBubble.svelte');
const ME_PANEL_PATH = path.join(SRC_DIR, 'components', 'MePanel.svelte');

function listSourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...listSourceFiles(full));
    } else if (/\.(?:svelte|ts|css)$/i.test(entry.name)) {
      out.push(full);
    }
  }
  return out;
}

function parseBlockVars(css: string, selectorRegex: RegExp): Record<string, string> {
  const match = css.match(selectorRegex);
  assert.ok(match && match[1], `Missing CSS block matching ${selectorRegex}`);
  const vars: Record<string, string> = {};
  for (const m of match[1].matchAll(/(--im-[a-z0-9-]+)\s*:\s*([^;]+);/gi)) {
    vars[m[1]!] = m[2]!.trim();
  }
  return vars;
}

function hexToRgb(hex: string): [number, number, number] {
  const norm = hex.trim().replace(/^#/, '');
  assert.match(norm, /^[0-9a-f]{6}$/i, `Expected 6-digit hex color, got "${hex}"`);
  return [
    parseInt(norm.slice(0, 2), 16),
    parseInt(norm.slice(2, 4), 16),
    parseInt(norm.slice(4, 6), 16),
  ];
}

function rgbToHex(r: number, g: number, b: number): string {
  const toByte = (v: number) => Math.max(0, Math.min(255, Math.round(v))).toString(16).padStart(2, '0');
  return `#${toByte(r)}${toByte(g)}${toByte(b)}`;
}

function compositeOver(fgColor: string, bgHex: string): string {
  const trimmed = fgColor.trim();
  if (/^#[0-9a-f]{6}$/i.test(trimmed)) return trimmed;
  const rgba = trimmed.match(/^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*(?:,\s*([0-9.]+)\s*)?\)$/i);
  assert.ok(rgba, `Expected hex or rgba color, got "${fgColor}"`);
  const fgR = Number(rgba[1]);
  const fgG = Number(rgba[2]);
  const fgB = Number(rgba[3]);
  const alpha = rgba[4] !== undefined ? Number(rgba[4]) : 1;
  const [bgR, bgG, bgB] = hexToRgb(bgHex);
  return rgbToHex(
    fgR * alpha + bgR * (1 - alpha),
    fgG * alpha + bgG * (1 - alpha),
    fgB * alpha + bgB * (1 - alpha),
  );
}

function relativeLuminance(hex: string): number {
  const [r, g, b] = hexToRgb(hex);
  const channels = [r, g, b].map((c) => {
    const v = c / 255;
    return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * channels[0]! + 0.7152 * channels[1]! + 0.0722 * channels[2]!;
}

function contrastRatio(fgHex: string, bgHex: string): number {
  const l1 = relativeLuminance(fgHex);
  const l2 = relativeLuminance(bgHex);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

describe('theme contrast & token hygiene', () => {
  const themeCss = fs.readFileSync(THEME_CSS_PATH, 'utf8');
  const avatarSrc = fs.readFileSync(AVATAR_SVELTE_PATH, 'utf8');
  const bubbleSrc = fs.readFileSync(MESSAGE_BUBBLE_PATH, 'utf8');
  const mePanelSrc = fs.readFileSync(ME_PANEL_PATH, 'utf8');
  const lightVars = parseBlockVars(themeCss, /:root\s*\{([\s\S]*?)\n\}/);
  const darkOverrides = parseBlockVars(themeCss, /\[data-theme="dark"\]\s*\{([\s\S]*?)\n\}/);
  const darkVars: Record<string, string> = { ...lightVars, ...darkOverrides };
  const definedTokens = new Set([...Object.keys(lightVars), ...Object.keys(darkOverrides)]);

  const pairs: Array<[string, string]> = [
    ['--im-text-primary', '--im-bg-canvas'],
    ['--im-text-primary', '--im-bg-surface'],
    ['--im-text-primary', '--im-bg-pinned'],
    ['--im-text-primary', '--im-bg-bubble-peer'],
    ['--im-text-primary', '--im-bg-bubble-self'],
    ['--im-text-secondary', '--im-bg-canvas'],
    ['--im-text-secondary', '--im-bg-surface'],
    ['--im-text-secondary', '--im-bg-pinned'],
    ['--im-text-secondary', '--im-bg-bubble-self'],
    ['--im-text-tertiary', '--im-bg-canvas'],
    ['--im-text-tertiary', '--im-bg-surface'],
    ['--im-text-tertiary', '--im-bg-pinned'],
    ['--im-text-tertiary', '--im-bg-bubble-peer'],
    ['--im-text-tertiary', '--im-bg-bubble-self'],
    ['--im-text-tertiary', '--im-bg-input'],
    ['--im-accent-text', '--im-bg-canvas'],
    ['--im-accent-text', '--im-bg-surface'],
    ['--im-accent-text', '--im-bg-pinned'],
    ['--im-accent-on-fill', '--im-accent-fill'],
    ['--im-accent-on-fill', '--im-accent-fill-hover'],
    ['--im-unread-on-fill', '--im-unread'],
    ['--im-warn', '--im-bg-canvas'],
    ['--im-warn', '--im-bg-surface'],
    ['--im-danger', '--im-bg-canvas'],
    ['--im-danger', '--im-bg-surface'],
    ['--im-success', '--im-bg-canvas'],
    ['--im-success', '--im-bg-surface'],
  ];

  function checkSoftAndQuoteContrast(
    mode: 'light' | 'dark',
    vars: Record<string, string>,
    quoteBgRegex: RegExp,
  ): string[] {
    const failures: string[] = [];
    for (const baseKey of ['--im-bg-surface', '--im-bg-canvas']) {
      const dangerSoftBg = compositeOver(vars['--im-danger-soft']!, vars[baseKey]!);
      const dangerSoftRatio = contrastRatio(vars['--im-danger']!, dangerSoftBg);
      if (dangerSoftRatio < 4.5) {
        failures.push(
          `${mode} --im-danger (${vars['--im-danger']}) on --im-danger-soft/${baseKey} (${dangerSoftBg}) = ${dangerSoftRatio.toFixed(2)}:1`,
        );
      }

      const successSoftBg = compositeOver(vars['--im-success-soft']!, vars[baseKey]!);
      const successSoftRatio = contrastRatio(vars['--im-success']!, successSoftBg);
      if (successSoftRatio < 4.5) {
        failures.push(
          `${mode} --im-success (${vars['--im-success']}) on --im-success-soft/${baseKey} (${successSoftBg}) = ${successSoftRatio.toFixed(2)}:1`,
        );
      }
    }

    const quoteMatch = bubbleSrc.match(quoteBgRegex);
    assert.ok(quoteMatch && quoteMatch[1], `Expected ${mode} .quote-box rgba background`);
    for (const bubbleBgKey of ['--im-bg-bubble-peer', '--im-bg-bubble-self']) {
      const qBg = compositeOver(quoteMatch[1]!, vars[bubbleBgKey]!);
      for (const fgKey of ['--im-text-secondary', '--im-text-tertiary', '--im-accent-text']) {
        const ratio = contrastRatio(vars[fgKey]!, qBg);
        if (ratio < 4.5) {
          failures.push(
            `${mode} ${fgKey} (${vars[fgKey]}) on .quote-box/${bubbleBgKey} (${qBg}) = ${ratio.toFixed(2)}:1`,
          );
        }
      }
    }
    return failures;
  }

  function extractRuleToken(css: string, selectorRegex: RegExp, prop: string): string | null {
    const block = css.match(selectorRegex);
    if (!block || !block[1]) return null;
    const match = block[1].match(new RegExp(`${prop}\\s*:\\s*var\\(\\s*(--im-[a-z0-9-]+)\\s*\\)`, 'i'));
    return match ? match[1]! : null;
  }

  it('meets WCAG AA >= 4.5:1 across all light theme pairs', () => {
    const failures: string[] = [];
    for (const [fg, bg] of pairs) {
      const ratio = contrastRatio(lightVars[fg]!, lightVars[bg]!);
      if (ratio < 4.5) {
        failures.push(`light ${fg} (${lightVars[fg]}) on ${bg} (${lightVars[bg]}) = ${ratio.toFixed(2)}:1`);
      }
    }
    failures.push(
      ...checkSoftAndQuoteContrast(
        'light',
        lightVars,
        /\.quote-box\s*\{[\s\S]*?background:\s*(rgba\([^)]+\))/i,
      ),
    );
    assert.deepEqual(failures, []);
  });

  it('meets WCAG AA >= 4.5:1 across all dark theme pairs', () => {
    const failures: string[] = [];
    for (const [fg, bg] of pairs) {
      const ratio = contrastRatio(darkVars[fg]!, darkVars[bg]!);
      if (ratio < 4.5) {
        failures.push(`dark ${fg} (${darkVars[fg]}) on ${bg} (${darkVars[bg]}) = ${ratio.toFixed(2)}:1`);
      }
    }
    failures.push(
      ...checkSoftAndQuoteContrast(
        'dark',
        darkVars,
        /:global\(\[data-theme="dark"\]\)\s*\.quote-box\s*\{[\s\S]*?background:\s*(rgba\([^)]+\))/i,
      ),
    );
    assert.deepEqual(failures, []);
  });

  it('meets WCAG AA >= 4.5:1 for MePanel .btn-danger-solid in light and dark themes', () => {
    const baseBg = extractRuleToken(mePanelSrc, /(?:^|\n)\s*\.btn-danger-solid\s*\{([\s\S]*?)\}/, 'background');
    const baseFg = extractRuleToken(mePanelSrc, /(?:^|\n)\s*\.btn-danger-solid\s*\{([\s\S]*?)\}/, 'color');
    assert.ok(baseBg, 'Expected .btn-danger-solid background token in MePanel.svelte');
    assert.ok(baseFg, 'Expected .btn-danger-solid color token in MePanel.svelte');

    const darkBg =
      extractRuleToken(
        mePanelSrc,
        /:global\(\[data-theme="dark"\]\)\s*\.btn-danger-solid\s*\{([\s\S]*?)\}/,
        'background',
      ) ?? baseBg;
    const darkFg =
      extractRuleToken(
        mePanelSrc,
        /:global\(\[data-theme="dark"\]\)\s*\.btn-danger-solid\s*\{([\s\S]*?)\}/,
        'color',
      ) ?? baseFg;

    const lightRatio = contrastRatio(lightVars[baseFg]!, lightVars[baseBg]!);
    const darkRatio = contrastRatio(darkVars[darkFg]!, darkVars[darkBg]!);
    const failures: string[] = [];
    if (lightRatio < 4.5) {
      failures.push(`light .btn-danger-solid ${baseFg} (${lightVars[baseFg]}) on ${baseBg} (${lightVars[baseBg]}) = ${lightRatio.toFixed(2)}:1`);
    }
    if (darkRatio < 4.5) {
      failures.push(`dark .btn-danger-solid ${darkFg} (${darkVars[darkFg]}) on ${darkBg} (${darkVars[darkBg]}) = ${darkRatio.toFixed(2)}:1`);
    }
    assert.deepEqual(failures, []);
  });

  it('meets WCAG AA >= 4.5:1 for all Avatar monogram palettes against --im-text-inverse', () => {
    const paletteBlock = avatarSrc.match(/const\s+PALETTES\s*=\s*\[([\s\S]*?)\];/);
    assert.ok(paletteBlock && paletteBlock[1], 'Expected PALETTES array in Avatar.svelte');
    const hexes = Array.from(paletteBlock[1].matchAll(/#[0-9a-f]{6}/gi)).map((m) => m[0]);
    assert.ok(hexes.length >= 12, 'Expected 6 gradient color pairs in Avatar.svelte');

    const failures: string[] = [];
    for (const stop of hexes) {
      const lightRatio = contrastRatio(lightVars['--im-text-inverse']!, stop);
      if (lightRatio < 4.5) {
        failures.push(`light --im-text-inverse (${lightVars['--im-text-inverse']}) on Avatar ${stop} = ${lightRatio.toFixed(2)}:1`);
      }
      const darkRatio = contrastRatio(darkVars['--im-text-inverse']!, stop);
      if (darkRatio < 4.5) {
        failures.push(`dark --im-text-inverse (${darkVars['--im-text-inverse']}) on Avatar ${stop} = ${darkRatio.toFixed(2)}:1`);
      }
    }
    assert.deepEqual(failures, []);
  });

  it('rejects undefined var(--im-*) references and raw #fff/#000 literals across web/src/', () => {
    const files = listSourceFiles(SRC_DIR);
    assert.ok(files.length > 0, 'Expected source files under web/src/ to scan');

    const undefinedRefs: string[] = [];
    const pureColorLiterals: string[] = [];

    for (const file of files) {
      const rel = path.relative(WEB_ROOT, file);
      const src = fs.readFileSync(file, 'utf8');

      for (const m of src.matchAll(/var\(\s*(--im-[a-z0-9-]+)\b/gi)) {
        const token = m[1]!;
        if (!definedTokens.has(token)) {
          undefinedRefs.push(`${rel}: ${token}`);
        }
      }

      const lines = src.split('\n');
      for (let i = 0; i < lines.length; i += 1) {
        const line = lines[i]!;
        // Ignore explanatory prose comments referencing "#000/#FFF" rules.
        const trimmed = line.trim();
        if (trimmed.startsWith('*') || trimmed.startsWith('/*') || trimmed.startsWith('//')) {
          continue;
        }
        if (/#(?:fff(?:fff)?|000(?:000)?)\b/i.test(line)) {
          pureColorLiterals.push(`${rel}:${i + 1}: ${trimmed}`);
        }
      }
    }

    assert.deepEqual(undefinedRefs, [], `Undefined theme tokens:\n${undefinedRefs.join('\n')}`);
    assert.deepEqual(pureColorLiterals, [], `Forbidden raw #fff/#000 literals:\n${pureColorLiterals.join('\n')}`);
  });
});
