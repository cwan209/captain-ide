import { style, type Style } from './screen.ts';

/** The design canvas palette (dark, design-v1). Truecolor; iTerm2 and Terminal.app both have it. */
export const C = {
  bg: null,
  text: '#D6D9DE',
  dim: '#7A818C',
  faint: '#4A505A',
  line: '#3A3F47',
  accent: '#E8A33D',
  accentBg: '#2A2310',
  focus: '#5B9BD5',
  red: '#E06C75',
  green: '#7FB77E',
  panelTitle: '#AEB4BD',
} as const;

export const S = {
  text: style({ fg: C.text }),
  dim: style({ fg: C.dim }),
  faint: style({ fg: C.faint }),
  bold: style({ fg: C.text, bold: true }),
  accent: style({ fg: C.accent }),
  accentBold: style({ fg: C.accent, bold: true }),
  red: style({ fg: C.red }),
  green: style({ fg: C.green }),
  border: style({ fg: C.line }),
  borderFocus: style({ fg: C.focus }),
  title: style({ fg: C.panelTitle, bold: true }),
  selected: style({ fg: C.text, bg: C.accentBg }),
  key: style({ fg: C.accent, bold: true }),
} satisfies Record<string, Style>;

export const TREE_STYLES = {
  box: style({ fg: C.line }),
  selectedBox: style({ fg: C.accent, bg: C.accentBg, bold: true }),
  litBox: style({ fg: C.red, bold: true }),
  /** Critical path: purple, so it never reads as the lit (needs you) red. */
  criticalBox: style({ fg: '#B48EAD' }),
  title: style({ fg: C.text }),
  meta: style({ fg: C.dim }),
  line: style({ fg: C.line }),
  dep: style({ fg: C.dim, italic: true }),
  barDone: style({ fg: C.accent }),
  barTodo: style({ fg: C.dim }),
};
