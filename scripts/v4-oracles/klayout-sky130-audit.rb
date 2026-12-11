# Track 6B — Independent Headless KLayout SKY130A DRC & Device-Extraction Audit
#
# Runs directly on binary GDSII streams emitted by `ep-kernel::rtl_to_gds`.
# Checks canonical SKY130A minimum widths, same-layer minimum spacings, and
# independently extracts NMOS (diff & poly - nwell) and PMOS (diff & poly & nwell)
# transistor counts from the flattened GDSII hierarchy.
#
# Invocation:
#   klayout -zz -r scripts/v4-oracles/klayout-sky130-audit.rb \
#     -rd gds=/path/to/design.gds -rd out=/path/to/report.json

require "json"

gds_path = $gds || raise("missing -rd gds=<path>")
out_path = $out || raise("missing -rd out=<path>")

layout = RBA::Layout.new
layout.read(gds_path)
top_cells = layout.top_cells
raise("GDSII contains no top cell: #{gds_path}") if top_cells.empty?
top = top_cells[0]

# Flatten copy in memory for independent polygon extraction & DRC
flat_layout = RBA::Layout.new
flat_layout.dbu = layout.dbu
flat_top = flat_layout.create_cell(top.name)
flat_top.copy_tree(top)
flat_top.flatten(true)

def load_region(layout, top_cell, layer_num, datatype)
  idx = layout.find_layer(layer_num, datatype)
  return RBA::Region.new if idx.nil?
  RBA::Region.new(top_cell.begin_shapes_rec(idx)).merged
end

nwell = load_region(flat_layout, flat_top, 64, 20)
diff  = load_region(flat_layout, flat_top, 65, 20)
poly  = load_region(flat_layout, flat_top, 66, 20)
licon = load_region(flat_layout, flat_top, 66, 44)
li1   = load_region(flat_layout, flat_top, 67, 20)
mcon  = load_region(flat_layout, flat_top, 67, 44)
met1  = load_region(flat_layout, flat_top, 68, 20)
via1  = load_region(flat_layout, flat_top, 68, 44)
met2  = load_region(flat_layout, flat_top, 69, 20)

# Database unit in microns (ep-chip emits 1 nm = 0.001 um).
dbu = flat_layout.dbu
to_dbu = ->(nm) { (nm.to_f / (dbu * 1000.0)).round }

rules = [
  ["Nwell", nwell, 840,  1270],
  ["Diff",  diff,  150,  270],
  ["Poly",  poly,  150,  210],
  ["Licon", licon, 170,  170],
  ["Li1",   li1,   170,  170],
  ["Mcon",  mcon,  170,  190],
  ["Met1",  met1,  140,  140],
  ["Via1",  via1,  150,  170],
  ["Met2",  met2,  140,  140],
]

violations = {}
total_violations = 0
rules.each do |name, region, min_w_nm, min_s_nm|
  w_err = region.width_check(to_dbu.call(min_w_nm)).count
  s_err = region.space_check(to_dbu.call(min_s_nm)).count
  violations["#{name}.min_width"] = w_err if w_err > 0
  violations["#{name}.min_space"] = s_err if s_err > 0
  total_violations += w_err + s_err
end

# Independent transistor gate extraction directly from GDSII mask booleans:
#   NMOS gate = (Diff & Poly) - Nwell
#   PMOS gate = (Diff & Poly) & Nwell
gate_all  = diff & poly
nmos_poly = (gate_all - nwell).merged
pmos_poly = (gate_all & nwell).merged

report = {
  "tool" => "klayout",
  "topCell" => top.name,
  "dbuUm" => dbu,
  "cellCount" => layout.cells,
  "drcClean" => total_violations == 0,
  "totalViolations" => total_violations,
  "violations" => violations,
  "extractedNmos" => nmos_poly.count,
  "extractedPmos" => pmos_poly.count,
}

File.write(out_path, JSON.pretty_generate(report))