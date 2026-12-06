export interface FormattedHoverLabel {
  name: string;
  detail: string | null;
}

export function formatHoverLabel(rawName: string, workspace?: string): FormattedHoverLabel;