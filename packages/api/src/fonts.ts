export type FontStyle = 'normal' | 'italic' | 'oblique';
export type FontDisplay = 'auto' | 'block' | 'swap' | 'fallback' | 'optional';
export type FontWeight = 'normal' | 'bold' | number;

export interface LoadFontOptions {
  style?: FontStyle;
  weight?: FontWeight;
  display?: FontDisplay;
}

export interface LoadedFont {
  family: string;
  url: string;
}

export function load(
  family: string,
  path: `${string}.woff2` | `${string}.ttf`,
  options?: LoadFontOptions,
): Promise<LoadedFont> {
  return window.ferrum.fonts.load(family, path, options) as Promise<LoadedFont>;
}
