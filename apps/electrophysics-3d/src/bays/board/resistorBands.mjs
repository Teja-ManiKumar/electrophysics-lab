/**
 * Priority 3 (v6.1) — True 4-Band EIA Resistor Color Code Calculator.
 */
const DIGIT_HEX = [
  0x111827, // 0 Black
  0x8b4513, // 1 Brown
  0xdc2626, // 2 Red
  0xf97316, // 3 Orange
  0xeab308, // 4 Yellow
  0x16a34a, // 5 Green
  0x2563eb, // 6 Blue
  0x9333ea, // 7 Violet
  0x6b7280, // 8 Grey
  0xf8fafc, // 9 White
];

const GOLD = 0xd4af37;
const SILVER = 0xcbd5e1;

/**
 * Return 4 RGB hex colors [digit1, digit2, multiplier, tolerance(5% gold)]
 * for any positive resistance in Ohms (e.g., 1000 -> Brown, Black, Red, Gold).
 */
export function resistorColorBandsHex(ohms) {
  const r = Number(ohms);
  if (!Number.isFinite(r) || r <= 0) {
    return [DIGIT_HEX[1], DIGIT_HEX[0], DIGIT_HEX[2], GOLD];
  }
  const exp = Math.floor(Math.log10(r)) - 1;
  const sig = Math.round(r / Math.pow(10, exp));
  let d1 = Math.floor(sig / 10);
  let d2 = sig % 10;
  let multExp = exp;
  if (d1 >= 10) {
    d1 = 1;
    d2 = 0;
    multExp += 1;
  }
  d1 = Math.max(0, Math.min(9, d1));
  d2 = Math.max(0, Math.min(9, d2));

  let multHex = GOLD;
  if (multExp === -2) multHex = SILVER;
  else if (multExp === -1) multHex = GOLD;
  else multHex = DIGIT_HEX[Math.max(0, Math.min(9, multExp))];

  return [DIGIT_HEX[d1], DIGIT_HEX[d2], multHex, GOLD];
}