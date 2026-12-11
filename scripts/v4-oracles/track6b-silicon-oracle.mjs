#!/usr/bin/env node
/**
 * Track 6B-Ext — Live KLayout (`klayout.db` DRC + Topological LVS) & OpenSTA
 * (Combinational + Sequential Setup/Hold) Differential Oracle on Self-Generated Silicon.
 *
 * Audits artifacts emitted directly by `ep-kernel::rtl_to_gds::compile_rtl_to_gds`:
 *   1. Live KLayout C++ engine (`python3 klayout-sky130-audit.py`):
 *      - Verifies GDSII & mapped Verilog SHA-256 integrity
 *      - Asserts 0 SKY130A DRC violations on `full_adder` and `counter3`
 *      - Asserts >= 1 `Poly.min_width` DRC violation on `inv_defect` (DRC negative control)
 *      - Runs `LayoutToNetlist` + `NetlistComparer` full topological graph-isomorphism LVS
 *        against `ep-kernel`'s extracted SPICE netlist (`lvsMatch === true`)
 *      - Runs a fail-closed LVS negative control (single-net gate swap in SPICE) and
 *        asserts KLayout `NetlistComparer` rejects it (`lvsMatch === false`)
 *   2. Live OpenSTA (`sta -no_splash -exit`) across SHA-256-pinned SKY130A FF/TT/SS Liberty:
 *      - Combinational (`full_adder`): virtual-clock max-delay arrival & slack + `FF < TT < SS`
 *      - Sequential (`counter3` with `sky130_fd_sc_hd__dfxtp_1`): real-clock reg-to-reg
 *        Setup (`-path_delay max`) AND Hold (`-path_delay min`) across `FF`, `TT`, `SS`
 *        with positive slack and strict `FF < TT < SS` monotonicity
 *
 * Usage:
 *   node scripts/v4-oracles/track6b-silicon-oracle.mjs --dump <path> [--lib-dir <dir>] [--require-live]
 */

import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path, { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const TRACK6B_DUMP_FORMAT = 'invention-lab/track6b-self-generated-silicon-oracle/1';

const here = path.dirname(fileURLToPath(import.meta.url));
const KLAYOUT_AUDIT_PY = join(here, 'klayout-sky130-audit.py');

export const SKY130_CORNERS = [
  { id: 'ff', name: 'ff_n40C_1v95', file: 'sky130_fd_sc_hd__ff_n40C_1v95.lib' },
  { id: 'tt', name: 'tt_025C_1v80', file: 'sky130_fd_sc_hd__tt_025C_1v80.lib' },
  { id: 'ss', name: 'ss_100C_1v60', file: 'sky130_fd_sc_hd__ss_100C_1v60.lib' },
];

export function artifactRoot() {
  return process.env.RUNNER_TEMP ?? tmpdir();
}

export function findBinary(name) {
  try {
    const out = execFileSync(
      process.platform === 'win32' ? 'where' : 'which',
      [name],
      { encoding: 'utf8', timeout: 10_000, stdio: ['ignore', 'pipe', 'ignore'] },
    ).trim();
    return out.length > 0 ? name : null;
  } catch {
    return null;
  }
}

export function findKlayoutPython() {
  const candidates = process.platform === 'win32' ? ['python', 'python3'] : ['python3', 'python'];
  for (const py of candidates) {
    try {
      const ver = execFileSync(
        py,
        ['-c', 'import klayout, klayout.db; print(getattr(klayout, "__version__", "ok"))'],
        { encoding: 'utf8', timeout: 10_000, stdio: ['ignore', 'pipe', 'ignore'] },
      ).trim();
      if (ver.length > 0) return { python: py, version: ver };
    } catch {
      // try next interpreter
    }
  }
  return null;
}

export function sha256Hex(buf) {
  return createHash('sha256').update(buf).digest('hex');
}

/** Build a self-contained OpenSTA TCL script (combinational virtual clock OR sequential real clock). */
export function buildOpenStaTcl({
  libPath,
  verilogPath,
  topModule,
  clockPeriodNs = 10.0,
  clockPort = null,
}) {
  const safeLib = libPath.replace(/\\/g, '/');
  const safeV = verilogPath.replace(/\\/g, '/');
  if (clockPort) {
    return [
      `read_liberty "${safeLib}"`,
      `read_verilog "${safeV}"`,
      `link_design ${topModule}`,
      `create_clock -name clk -period ${clockPeriodNs} [get_ports ${clockPort}]`,
      `puts "=== TRACK6B_STA_SETUP ==="`,
      `report_checks -from [all_registers -clock_pins] -to [all_registers -data_pins] -path_delay max -fields {slew cap input_pins} -digits 4`,
      `puts "=== TRACK6B_STA_HOLD ==="`,
      `report_checks -from [all_registers -clock_pins] -to [all_registers -data_pins] -path_delay min -fields {slew cap input_pins} -digits 4`,
      '',
    ].join('\n');
  }
  return [
    `read_liberty "${safeLib}"`,
    `read_verilog "${safeV}"`,
    `link_design ${topModule}`,
    `create_clock -name vclk -period ${clockPeriodNs}`,
    `set_input_delay 0.5 -clock vclk [all_inputs]`,
    `set_output_delay 0.5 -clock vclk [all_outputs]`,
    `report_checks -path_delay max -fields {slew cap input_pins} -digits 4`,
    '',
  ].join('\n');
}

/** Parse a single OpenSTA `report_checks` block for arrival time (ns) and slack (ns). */
export function parseOpenStaReport(stdout) {
  const arrivalMatch = stdout.match(/^\s*([+-]?\d+(?:\.\d+)?)\s+data arrival time\b/m);
  const slackMatch = stdout.match(/^\s*([+-]?\d+(?:\.\d+)?)\s+slack\s+\((MET|VIOLATED)\)/m);
  const errorLines = stdout
    .split(/\r?\n/)
    .filter((l) => /^\s*Error:/i.test(l));

  if (errorLines.length > 0) {
    throw new Error(`OpenSTA reported errors: ${errorLines.join(' | ')}`);
  }
  if (!arrivalMatch || !slackMatch) {
    throw new Error('OpenSTA report missing data arrival time or slack line');
  }
  return {
    arrivalNs: Number(arrivalMatch[1]),
    slackNs: Number(slackMatch[1]),
    status: slackMatch[2],
  };
}

/** Parse dual Setup + Hold OpenSTA report emitted for sequential designs. */
export function parseSequentialOpenStaReport(stdout) {
  const setupIdx = stdout.indexOf('=== TRACK6B_STA_SETUP ===');
  const holdIdx = stdout.indexOf('=== TRACK6B_STA_HOLD ===');
  if (setupIdx < 0 || holdIdx < 0 || holdIdx <= setupIdx) {
    throw new Error('Sequential OpenSTA output missing SETUP/HOLD section markers');
  }
  const setupBlock = stdout.slice(setupIdx, holdIdx);
  const holdBlock = stdout.slice(holdIdx);
  return {
    setup: parseOpenStaReport(setupBlock),
    hold: parseOpenStaReport(holdBlock),
  };
}

/** Inject a deliberate single-transistor gate-net fault into a SPICE netlist for fail-closed LVS testing. */
export function mutateSpiceForLvsNegCtrl(spiceText) {
  let mutated = false;
  const lines = spiceText.split(/\r?\n/).map((line) => {
    if (!mutated && /^M[NP]\d+\s+/i.test(line.trim())) {
      const tokens = line.trim().split(/\s+/);
      if (tokens.length >= 6) {
        // Tie the first transistor's gate to a bogus short-circuit net `VDD` (or `VSS`).
        tokens[2] = tokens[2] === 'VDD' ? 'VSS' : 'VDD';
        mutated = true;
        return tokens.join(' ');
      }
    }
    return line;
  });
  if (!mutated) {
    throw new Error('Could not find a MOSFET line to mutate for LVS negative control');
  }
  return lines.join('\n') + '\n';
}

/** Validate `ep-kernel` dump integrity and self-consistency (runs everywhere). */
export function verifyDumpIntegrity(dump) {
  if (dump?.format !== TRACK6B_DUMP_FORMAT) {
    throw new Error(`unexpected Track 6B dump format: ${dump?.format}`);
  }
  if (!Array.isArray(dump.cases) || dump.cases.length < 3) {
    throw new Error(`expected >= 3 Track 6B cases, got ${dump?.cases?.length ?? 0}`);
  }
  for (const c of dump.cases) {
    const gdsBuf = Buffer.from(c.gdsiiBase64, 'base64');
    if (gdsBuf.length !== c.gdsiiByteLen) {
      throw new Error(`${c.id}: GDSII byte length mismatch (${gdsBuf.length} vs ${c.gdsiiByteLen})`);
    }
    const gdsHash = sha256Hex(gdsBuf);
    if (gdsHash !== c.gdsiiSha256) {
      throw new Error(`${c.id}: GDSII SHA-256 mismatch`);
    }
    const vHash = sha256Hex(Buffer.from(c.mappedVerilog, 'utf8'));
    if (vHash !== c.mappedVerilogSha256) {
      throw new Error(`${c.id}: mappedVerilog SHA-256 mismatch`);
    }
    if (c.epKernel.drcClean !== c.expectDrcClean) {
      throw new Error(`${c.id}: ep-kernel drcClean=${c.epKernel.drcClean} != expect ${c.expectDrcClean}`);
    }
    if (!c.epKernel.lvsClean) {
      throw new Error(`${c.id}: ep-kernel LVS not clean`);
    }
  }
}

export function runSiliconOracle(dump, { libDir = null, requireLive = false } = {}) {
  verifyDumpIntegrity(dump);

  const klayoutPy = findKlayoutPython();
  const staBin = findBinary('sta');
  if (!klayoutPy || !staBin) {
    const missing = [!klayoutPy && 'klayout.db', !staBin && 'sta'].filter(Boolean).join(', ');
    const msg = `TRACK6B-SILICON-ORACLE-SKIP: external tool(s) not found on PATH: ${missing} (${dump.cases.length} self-generated GDSII/Verilog bundles SHA-256 verified locally).`;
    if (requireLive) {
      throw new Error(`FAIL-CLOSED (--require-live): ${msg}`);
    }
    console.log(msg);
    console.error(msg);
    return { skipped: true, passed: false, klayoutResults: [], staResults: [] };
  }

  const workDir = mkdtempSync(join(artifactRoot(), 'track6b-silicon-'));
  const klayoutResults = [];
  const staResults = [];
  const failures = [];

  try {
    // 1. Live KLayout C++ DRC + Full LayoutToNetlist/NetlistComparer Topological LVS
    for (const c of dump.cases) {
      const gdsPath = join(workDir, `${c.id}.gds`);
      const spicePath = join(workDir, `${c.id}.spice`);
      const outJson = join(workDir, `${c.id}.klayout.json`);
      writeFileSync(gdsPath, Buffer.from(c.gdsiiBase64, 'base64'));
      writeFileSync(spicePath, c.spiceNetlist, 'utf8');

      execFileSync(
        klayoutPy.python,
        [KLAYOUT_AUDIT_PY, '--gds', gdsPath, '--spice', spicePath, '--out', outJson],
        { encoding: 'utf8', timeout: 60_000, maxBuffer: 16 * 1024 * 1024 },
      );

      const rep = JSON.parse(readFileSync(outJson, 'utf8'));
      const drcOk = rep.drcClean === c.expectDrcClean;
      const nmosOk = rep.extractedNmos === c.epKernel.extractedNmos;
      const pmosOk = rep.extractedPmos === c.epKernel.extractedPmos;
      const lvsOk = rep.lvsPerformed && rep.lvsMatch === c.expectLvsClean;
      const ok = drcOk && nmosOk && pmosOk && lvsOk;

      if (!ok) {
        failures.push(
          `${c.id} (KLayout ${rep.klayoutVersion}): drcClean=${rep.drcClean} (expect ${c.expectDrcClean}, violations=${JSON.stringify(rep.violations)}), lvsMatch=${rep.lvsMatch} (missingPorts=${JSON.stringify(rep.missingLabeledPorts)}), NMOS=${rep.extractedNmos}/${c.epKernel.extractedNmos}, PMOS=${rep.extractedPmos}/${c.epKernel.extractedPmos}, nets=${rep.extractedNets}/${rep.refNets}`,
        );
      }
      klayoutResults.push({ id: c.id, ok, ...rep });
      console.log(
        `[KLAYOUT PASS=${ok}] ${c.id.padEnd(28)} v${rep.klayoutVersion} | drcClean=${String(rep.drcClean).padEnd(5)} viol=${rep.totalViolations} | lvsIso=${rep.lvsMatch} (NMOS=${rep.extractedNmos} PMOS=${rep.extractedPmos} nets=${rep.extractedNets}/${rep.refNets})`,
      );
    }

    // 1b. Fail-Closed LVS Negative Control: Mutated SPICE MUST be rejected by KLayout NetlistComparer
    const fullAdderCase = dump.cases.find((x) => x.id === 'sky130-full-adder');
    if (!fullAdderCase) {
      throw new Error('sky130-full-adder case missing for LVS negative control');
    }
    const negGdsPath = join(workDir, 'sky130-full-adder.gds');
    const negSpicePath = join(workDir, 'sky130-full-adder.mutated.spice');
    const negOutJson = join(workDir, 'sky130-full-adder.lvs-negctrl.json');
    writeFileSync(negSpicePath, mutateSpiceForLvsNegCtrl(fullAdderCase.spiceNetlist), 'utf8');
    execFileSync(
      klayoutPy.python,
      [KLAYOUT_AUDIT_PY, '--gds', negGdsPath, '--spice', negSpicePath, '--out', negOutJson],
      { encoding: 'utf8', timeout: 60_000, maxBuffer: 16 * 1024 * 1024 },
    );
    const negRep = JSON.parse(readFileSync(negOutJson, 'utf8'));
    const negOk = negRep.lvsPerformed && negRep.lvsMatch === false;
    if (!negOk) {
      failures.push(
        `sky130-lvs-short-negctrl (KLayout): mutated SPICE was NOT rejected (lvsMatch=${negRep.lvsMatch})`,
      );
    }
    console.log(
      `[KLAYOUT LVS-NEGCTRL PASS=${negOk}] sky130-full-adder-mutated    single-gate short rejected -> lvsIso=${negRep.lvsMatch}`,
    );

    // 2. Live OpenSTA 3-Corner (FF/TT/SS) Audit on self-generated mapped SKY130A Verilog
    if (!libDir) {
      throw new Error('--lib-dir is required when running live OpenSTA');
    }
    for (const c of dump.cases.filter((x) => x.runOpenSta)) {
      const vPath = join(workDir, `${c.id}.v`);
      writeFileSync(vPath, c.mappedVerilog, 'utf8');
      const isSeq = Boolean(c.clockPort);
      const cornerData = {};

      for (const corner of SKY130_CORNERS) {
        const libPath = join(libDir, corner.file);
        if (!existsSync(libPath)) {
          throw new Error(`missing pinned SKY130A Liberty file: ${libPath}`);
        }
        const tclPath = join(workDir, `${c.id}.${corner.id}.tcl`);
        writeFileSync(
          tclPath,
          buildOpenStaTcl({
            libPath,
            verilogPath: vPath,
            topModule: c.moduleName,
            clockPeriodNs: 10.0,
            clockPort: c.clockPort ?? null,
          }),
          'utf8',
        );
        const stdout = execFileSync(staBin, ['-no_splash', '-exit', tclPath], {
          encoding: 'utf8',
          timeout: 60_000,
          maxBuffer: 16 * 1024 * 1024,
        });

        if (isSeq) {
          const parsed = parseSequentialOpenStaReport(stdout);
          cornerData[corner.id] = parsed;
          if (parsed.setup.status !== 'MET' || !(parsed.setup.arrivalNs > 0)) {
            failures.push(
              `${c.id} (OpenSTA ${corner.id} SETUP): status=${parsed.setup.status}, arrival=${parsed.setup.arrivalNs} ns`,
            );
          }
          if (parsed.hold.status !== 'MET' || !(parsed.hold.arrivalNs > 0)) {
            failures.push(
              `${c.id} (OpenSTA ${corner.id} HOLD): status=${parsed.hold.status}, arrival=${parsed.hold.arrivalNs} ns`,
            );
          }
          console.log(
            `[OPENSTA ${corner.id.toUpperCase()} SEQ] ${c.id.padEnd(24)} setupArr=${parsed.setup.arrivalNs.toFixed(4)}ns (slack=${parsed.setup.slackNs.toFixed(4)}ns ${parsed.setup.status}) | holdArr=${parsed.hold.arrivalNs.toFixed(4)}ns (slack=${parsed.hold.slackNs.toFixed(4)}ns ${parsed.hold.status})`,
          );
        } else {
          const parsed = parseOpenStaReport(stdout);
          cornerData[corner.id] = parsed;
          if (parsed.status !== 'MET' || !(parsed.arrivalNs > 0)) {
            failures.push(
              `${c.id} (OpenSTA ${corner.id}): status=${parsed.status}, arrival=${parsed.arrivalNs} ns`,
            );
          }
          console.log(
            `[OPENSTA ${corner.id.toUpperCase()} COMB] ${c.id.padEnd(23)} arrival=${parsed.arrivalNs.toFixed(4)} ns | slack=${parsed.slackNs.toFixed(4)} ns (${parsed.status})`,
          );
        }
      }

      if (isSeq) {
        const setupMono =
          cornerData.ff.setup.arrivalNs < cornerData.tt.setup.arrivalNs &&
          cornerData.tt.setup.arrivalNs < cornerData.ss.setup.arrivalNs;
        const holdMono =
          cornerData.ff.hold.arrivalNs < cornerData.tt.hold.arrivalNs &&
          cornerData.tt.hold.arrivalNs < cornerData.ss.hold.arrivalNs;
        if (!setupMono || !holdMono) {
          failures.push(
            `${c.id} (OpenSTA SEQ): corner monotonicity violated (setupMono=${setupMono}, holdMono=${holdMono})`,
          );
        }
        staResults.push({ id: c.id, mode: 'sequential', setupMono, holdMono, corners: cornerData });
      } else {
        const monotone =
          cornerData.ff.arrivalNs < cornerData.tt.arrivalNs &&
          cornerData.tt.arrivalNs < cornerData.ss.arrivalNs;
        if (!monotone) {
          failures.push(
            `${c.id} (OpenSTA COMB): corner monotonicity violated (FF=${cornerData.ff.arrivalNs}, TT=${cornerData.tt.arrivalNs}, SS=${cornerData.ss.arrivalNs})`,
          );
        }
        staResults.push({ id: c.id, mode: 'combinational', monotone, corners: cornerData });
      }
    }
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }

  if (failures.length > 0) {
    throw new Error(`Track 6B-Ext live KLayout/OpenSTA audit FAILED:\n  - ${failures.join('\n  - ')}`);
  }
  console.log(
    `TRACK6B-SILICON-ORACLE-PASS: ${klayoutResults.length} self-generated GDSII designs verified (DRC + full LayoutToNetlist/NetlistComparer LVS + LVS negative control) in live KLayout (${klayoutPy.version}) + ${staResults.length} mapped SKY130A netlists (combinational + sequential dfxtp_1 Setup/Hold) verified across FF/TT/SS in live OpenSTA.`,
  );
  return { skipped: false, passed: true, klayoutResults, staResults };
}

function main() {
  const argv = process.argv.slice(2);
  const requireLive = argv.includes('--require-live');
  const getArg = (flag) => {
    const idx = argv.indexOf(flag);
    return idx >= 0 && idx + 1 < argv.length ? argv[idx + 1] : null;
  };
  const dumpPath = getArg('--dump');
  const libDir = getArg('--lib-dir');
  if (!dumpPath) {
    throw new Error(
      'Usage: track6b-silicon-oracle.mjs --dump <json-path> [--lib-dir <dir>] [--require-live]',
    );
  }
  const dump = JSON.parse(readFileSync(dumpPath, 'utf8'));
  runSiliconOracle(dump, { libDir, requireLive });
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main();
}