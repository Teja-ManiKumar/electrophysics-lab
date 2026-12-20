/* Full RV32I 2.1 + M 2.0 compiled-ELF differential benchmark against qemu-riscv32.
 * Exercises all 45 architectural instructions:
 *   LUI, AUIPC, JAL, JALR (odd-address LSB masking & negative offset),
 *   BEQ, BNE, BLT, BGE, BLTU, BGEU (taken, not-taken, and backward loop),
 *   SB, SH, SW, LB, LH, LW, LBU, LHU (with negative offsets), FENCE,
 *   ADDI, SLTI, SLTIU, XORI, ORI, ANDI, SLLI, SRLI, SRAI,
 *   ADD, SUB, SLL, SLT, SLTU, XOR, SRL, SRA (& 31 shift masking), OR, AND,
 *   MUL, MULH, MULHSU, MULHU, DIV, DIVU, REM, REMU, and ECALL.
 * Emits 20 little-endian result words (80 bytes) via Linux write(1, ptr, 80).
 */
.option norvc
.option norelax
.section .text
.global _start
_start:
  /* Word 0: LUI + AUIPC PC-relative delta (layout-independent) -> 0x12345004 */
  lui   t0, 0x12345
  auipc t1, 0
  auipc t2, 0
  sub   t2, t2, t1
  or    s0, t0, t2

  /* Word 1: ADDI / XORI / ORI / ANDI with negative 12-bit sign-extended imms -> 0xfffff930 */
  addi  t0, zero, -5
  xori  t0, t0, -1
  ori   t0, t0, 0x130
  andi  t0, t0, -16
  addi  t1, zero, -2048
  add   s1, t0, t1

  /* Word 2: SLTI / SLTIU / SLT / SLTU signed & unsigned edge matrix -> 0x00000055 */
  lui   t0, 0x80000
  addi  t1, zero, 1
  addi  t2, zero, -1
  slti  a3, t0, 0
  slti  a4, t1, -1
  sltiu a5, zero, -1
  sltiu a6, t2, -1
  slt   t3, t0, t1
  sltu  t4, t0, t1
  sltu  t5, t1, t0
  slt   t6, t1, t0
  slli  a4, a4, 1
  slli  a5, a5, 2
  slli  a6, a6, 3
  slli  t3, t3, 4
  slli  t4, t4, 5
  slli  t5, t5, 6
  slli  t6, t6, 7
  or    s2, a3, a4
  or    s2, s2, a5
  or    s2, s2, a6
  or    s2, s2, t3
  or    s2, s2, t4
  or    s2, s2, t5
  or    s2, s2, t6

  /* Word 3: SLLI / SRLI / SRAI sign vs logical shift -> 0xf0000008 */
  lui   t0, 0x80000
  ori   t0, t0, 0x001
  srai  t1, t0, 4
  srli  t2, t0, 4
  slli  t3, t0, 3
  xor   t4, t1, t2
  or    s3, t4, t3

  /* Word 4: SLL / SRL / SRA (& 31 shift-amount masking) + SUB / XOR / OR / AND -> 0xf8010100 */
  lui   t0, 0x80001
  addi  t1, zero, 0x24
  sra   t2, t0, t1
  srl   t3, t0, t1
  sll   t4, t0, t1
  sub   t5, t2, t3
  or    t5, t5, t4
  and   t6, t2, t3
  xor   s4, t5, t6

  /* Word 5: All 6 conditional branches (taken + not-taken) + backward loop -> 0x000a0555 */
  lui   t0, 0x80000
  addi  t1, zero, 1
  addi  t2, zero, 1
  addi  s5, zero, 0

  slli  s5, s5, 1
  beq   t1, t2, 1f
  ori   s5, s5, 1
1:
  slli  s5, s5, 1
  beq   t0, t1, 1f
  ori   s5, s5, 1
1:
  slli  s5, s5, 1
  bne   t0, t1, 1f
  ori   s5, s5, 1
1:
  slli  s5, s5, 1
  bne   t1, t2, 1f
  ori   s5, s5, 1
1:
  slli  s5, s5, 1
  blt   t0, t1, 1f
  ori   s5, s5, 1
1:
  slli  s5, s5, 1
  blt   t1, t0, 1f
  ori   s5, s5, 1
1:
  slli  s5, s5, 1
  bge   t1, t0, 1f
  ori   s5, s5, 1
1:
  slli  s5, s5, 1
  bge   t0, t1, 1f
  ori   s5, s5, 1
1:
  slli  s5, s5, 1
  bltu  t1, t0, 1f
  ori   s5, s5, 1
1:
  slli  s5, s5, 1
  bltu  t0, t1, 1f
  ori   s5, s5, 1
1:
  slli  s5, s5, 1
  bgeu  t0, t1, 1f
  ori   s5, s5, 1
1:
  slli  s5, s5, 1
  bgeu  t1, t0, 1f
  ori   s5, s5, 1
1:
  addi  t3, zero, 4
  addi  t4, zero, 0
loop_sum:
  add   t4, t4, t3
  addi  t3, t3, -1
  bne   t3, zero, loop_sum
  slli  t4, t4, 16
  or    s5, s5, t4

  /* Word 6: JAL subroutine + JALR odd-LSB masking + negative offset + x0 pin -> 0x00000180 */
  addi  a0, zero, 41
  jal   ra, helper_fn
  sltu  t1, zero, ra
  slli  t1, t1, 8
  lla   t0, jalr_odd_target
  addi  t0, t0, 5
  jalr  zero, -4(t0)
  addi  a0, a0, 99
jalr_odd_target:
  add   s6, a0, t1
  add   s6, s6, zero

  /* Words 7..11: SW/SB/SH + FENCE + LW/LB/LBU/LH/LHU with negative S/I offsets */
  lla   t0, scratch_buf
  addi  t0, t0, 8
  lui   t1, 0x11223
  addi  t1, t1, 0x344
  sw    t1, -8(t0)
  addi  t2, zero, 0x85
  sb    t2, -7(t0)
  lui   t3, 0x80010
  srli  t3, t3, 16
  sh    t3, -6(t0)
  fence iorw, iorw
  lw    s7, -8(t0)          /* 0x80018544 */
  lb    s8, -7(t0)          /* 0xffffff85 */
  lbu   s9, -7(t0)          /* 0x00000085 */
  lh    s10, -6(t0)         /* 0xffff8001 */
  lhu   s11, -6(t0)         /* 0x00008001 */

  /* Store Words 0..11 */
  lla   a1, result_words
  sw    s0, 0(a1)
  sw    s1, 4(a1)
  sw    s2, 8(a1)
  sw    s3, 12(a1)
  sw    s4, 16(a1)
  sw    s5, 20(a1)
  sw    s6, 24(a1)
  sw    s7, 28(a1)
  sw    s8, 32(a1)
  sw    s9, 36(a1)
  sw    s10, 40(a1)
  sw    s11, 44(a1)

  /* Words 12..19: Non-trivial signed/unsigned RV32M corners */
  addi  t0, zero, -7
  addi  t1, zero, 13
  mul   t2, t0, t1          /* Word 12: -91 = 0xffffffa5 */
  sw    t2, 48(a1)

  lui   t0, 0xc0000
  addi  t0, t0, -1          /* -0x40000001 */
  mulh  t2, t0, t0          /* Word 13: 0x10000000 */
  sw    t2, 52(a1)

  addi  t0, zero, -1
  mulhsu t2, t0, t0         /* Word 14: 0xffffffff */
  sw    t2, 56(a1)

  mulhu t2, t0, t0          /* Word 15: 0xfffffffe */
  sw    t2, 60(a1)

  addi  t0, zero, -100
  addi  t1, zero, 7
  div   t2, t0, t1          /* Word 16: -14 = 0xfffffff2 */
  sw    t2, 64(a1)

  rem   t2, t0, t1          /* Word 17: -2 = 0xfffffffe */
  sw    t2, 68(a1)

  divu  t2, t0, t1          /* Word 18: 0x24924916 */
  sw    t2, 72(a1)

  remu  t2, t0, t1          /* Word 19: 0x00000002 */
  sw    t2, 76(a1)

  /* Linux RISC-V write(1, result_words, 80) + exit(0) */
  addi  a0, zero, 1
  addi  a2, zero, 80
  addi  a7, zero, 64
  ecall
  addi  a0, zero, 0
  addi  a7, zero, 93
  ecall

helper_fn:
  addi  t0, zero, 3
  mul   a0, a0, t0
  addi  a0, a0, 5
  jalr  zero, 0(ra)

.section .data
.balign 4
scratch_buf:
  .zero 16
result_words:
  .zero 80