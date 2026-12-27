//! TODO V3-025 — Unstructured 2D/3D Conforming Mesh Generator & Adaptive h-Refinement Oracles:
//! 1. Multi-layer CPW + transmon pocket + metallic enclosure box: 2D CDT + Ruppert quality refinement
//!    (min_angle >= 20 deg, local size field h(x,y) around corners/gaps) -> conforming 3D layered
//!    tetrahedral extrusion with zero inverted tets, watertight manifoldness, exact volume & aspect ratio bounds.
//! 2. General 3D Bowyer-Watson tetrahedralization + Zienkiewicz-Zhu error estimator + Dorfler marking
//!    + conforming 2D & 3D adaptive h-refinement.
//! 3. Fail-closed negative controls: self-intersecting polygons, crossing constraints, zero-thickness
//!    layers, coplanar 3D solids, and non-finite coordinates.

use ep_em::mesh::{
    delaunay_tetrahedralize_3d, dorfler_mark, extrude_layered_mesh_3d, generate_cdt_2d,
    refine_mesh_2d_adaptive, refine_mesh_3d_adaptive, validate_simple_polygon_2d,
    zz_error_indicators_2d, zz_error_indicators_3d, MeshError, Pslg2D, RuppertOptions,
};
use std::collections::HashSet;

#[test]
fn v3_025_multilayer_cpw_transmon_enclosure_3d_mesh_oracle() {
    // Metallic enclosure box: [-3.0, 3.0] x [-2.5, 2.5] mm
    // CPW feedline center strip: [-3.0, -0.8] x [-0.15, 0.15]
    // Transmon pocket cutout: [-0.8, 0.8] x [-0.6, 0.6]
    let vertices = vec![
        // Outer metallic enclosure boundary (CCW, indices 0..5 with CPW port vertices on left wall)
        [-3.0, -2.5],  // 0
        [3.0, -2.5],   // 1
        [3.0, 2.5],    // 2
        [-3.0, 2.5],   // 3
        [-3.0, 0.15],  // 4 (CPW top edge at port)
        [-3.0, -0.15], // 5 (CPW bottom edge at port)
        // Transmon pocket boundary (indices 6..11, including CPW junctions on left edge of pocket)
        [-0.8, -0.6],  // 6
        [0.8, -0.6],   // 7
        [0.8, 0.6],    // 8
        [-0.8, 0.6],   // 9
        [-0.8, 0.15],  // 10
        [-0.8, -0.15], // 11
    ];

    let pslg = Pslg2D {
        vertices,
        outer_boundary: vec![0, 1, 2, 3, 4, 5],
        constraint_segments: vec![
            // CPW center conductor edges
            [4, 10],
            [5, 11],
            // Transmon pocket perimeter
            [6, 7],
            [7, 8],
            [8, 9],
            [9, 10],
            [10, 11],
            [11, 6],
        ],
    };

    // Local size field h(x, y): fine around CPW corners & transmon pocket, coarser near outer box
    let size_field = |p: [f64; 2]| -> f64 {
        let d_pocket = ((p[0].abs() - 0.8).max(0.0)).hypot((p[1].abs() - 0.6).max(0.0));
        let d_cpw = if p[0] <= -0.8 {
            (p[1].abs() - 0.15).max(0.0)
        } else {
            f64::INFINITY
        };
        let d_feat = d_pocket.min(d_cpw);
        (0.28 + 0.45 * d_feat).min(1.0)
    };

    // 2D region classification: 1 = CPW signal trace, 2 = Transmon pocket, 3 = Ground plane
    let region_2d = |p: [f64; 2]| -> u32 {
        if p[0] >= -0.8 && p[0] <= 0.8 && p[1] >= -0.6 && p[1] <= 0.6 {
            2 // Transmon pocket
        } else if p[0] <= -0.8 && p[1] >= -0.15 && p[1] <= 0.15 {
            1 // CPW center trace
        } else {
            3 // Ground plane
        }
    };

    let mesh_2d = generate_cdt_2d(
        &pslg,
        RuppertOptions {
            min_angle_deg: 20.0,
            max_edge_len: 1.0,
            max_steiner_points: 1500,
        },
        size_field,
        region_2d,
    )
    .expect("2D CDT + Ruppert refinement must succeed");

    let q2 = mesh_2d.verify_quality();
    assert_eq!(q2.inverted_elements, 0, "zero inverted 2D triangles");
    assert_eq!(q2.non_manifold_edges, 0, "zero non-manifold 2D edges");
    assert_eq!(q2.hanging_nodes, 0, "zero 2D hanging nodes");
    assert!(
        q2.min_angle_deg >= 20.0 - 1e-6,
        "Ruppert min angle {:.2} deg must satisfy >= 20 deg",
        q2.min_angle_deg
    );
    assert!(
        (q2.total_area - 30.0).abs() < 1e-9,
        "2D enclosure area {:.6} must equal 6.0 x 5.0 = 30.0 mm^2",
        q2.total_area
    );

    // Multi-layer 3D extrusion: Substrate [-0.50, 0.00], Patterned metal/pocket [0.00, 0.20],
    // Near-field cavity [0.20, 1.00], Upper metallic enclosure cavity [1.00, 2.50]
    let z_levels = [-0.50, 0.00, 0.20, 1.00, 2.50];
    let mesh_3d = extrude_layered_mesh_3d(&mesh_2d, &z_levels, |layer, base_reg, _c| match layer {
        0 => 10, // Sapphire/Silicon substrate
        1 => match base_reg {
            1 => 20, // Superconducting CPW center conductor
            2 => 21, // Transmon pocket vacuum cutout
            _ => 22, // Superconducting ground plane
        },
        _ => 30, // Vacuum cavity inside metallic enclosure box
    })
    .expect("3D layered extrusion must succeed");

    let q3 = mesh_3d.verify_quality();
    assert_eq!(q3.inverted_elements, 0, "zero inverted tetrahedra");
    assert_eq!(q3.non_manifold_faces, 0, "watertight manifold 3D faces");
    assert_eq!(q3.hanging_nodes, 0, "zero 3D hanging nodes");
    assert!(
        q3.interior_faces > 0 && q3.boundary_faces > 0,
        "mesh must have interior and boundary faces"
    );
    assert!(
        (q3.total_volume - 90.0).abs() < 1e-8,
        "3D enclosure volume {:.6} must equal 6.0 x 5.0 x 3.0 = 90.0 mm^3",
        q3.total_volume
    );
    assert!(
        q3.max_aspect_ratio < 30.0,
        "3D element aspect ratio {:.2} must stay within verified bounds (< 30.0)",
        q3.max_aspect_ratio
    );

    let unique_regions: HashSet<u32> = mesh_3d.region_ids.iter().copied().collect();
    for expected in [10u32, 20, 21, 22, 30] {
        assert!(
            unique_regions.contains(&expected),
            "expected multi-material region tag {expected} missing"
        );
    }
}

#[test]
fn v3_025_general_3d_bowyer_watson_and_adaptive_dorfler_refinement() {
    // 1. General 3D Bowyer-Watson tetrahedralization on unit cube + interior nodes
    let pts_3d = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        [0.0, 1.0, 1.0],
        [0.5, 0.5, 0.5],
        [0.25, 0.25, 0.25],
        [0.75, 0.75, 0.75],
    ];
    let mut tet_mesh = delaunay_tetrahedralize_3d(&pts_3d, |c| if c[2] < 0.5 { 1 } else { 2 })
        .expect("3D Bowyer-Watson tetrahedralization must succeed");

    let q_init = tet_mesh.verify_quality();
    assert_eq!(q_init.inverted_elements, 0);
    assert_eq!(q_init.non_manifold_faces, 0);
    assert_eq!(q_init.hanging_nodes, 0);
    assert!((q_init.total_volume - 1.0).abs() < 1e-9);

    // 3D Zienkiewicz-Zhu error estimator + Dorfler marking + conforming edge-shell refinement
    let eval_u3 = |p: [f64; 3]| -> f64 {
        let r2 = (p[0] - 0.2).powi(2) + (p[1] - 0.2).powi(2) + (p[2] - 0.2).powi(2);
        (-8.0 * r2).exp()
    };
    let u3_before: Vec<f64> = tet_mesh.vertices.iter().copied().map(eval_u3).collect();
    let eta3_before = zz_error_indicators_3d(&tet_mesh, &u3_before).unwrap();
    let total_err3_before: f64 = eta3_before.iter().map(|e| e * e).sum::<f64>().sqrt();
    let marked3 = dorfler_mark(&eta3_before, 0.5).unwrap();
    assert!(!marked3.is_empty());

    refine_mesh_3d_adaptive(&mut tet_mesh, &marked3);
    let q_ref3 = tet_mesh.verify_quality();
    assert!(q_ref3.num_tetrahedra > q_init.num_tetrahedra);
    assert_eq!(q_ref3.inverted_elements, 0);
    assert_eq!(q_ref3.non_manifold_faces, 0);
    assert_eq!(q_ref3.hanging_nodes, 0);
    assert!((q_ref3.total_volume - 1.0).abs() < 1e-9);
    assert!(total_err3_before > 0.0);

    // 2. 2D Zienkiewicz-Zhu error estimator + Dorfler marking + conforming Rivara bisection
    let pslg = Pslg2D {
        vertices: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        outer_boundary: vec![0, 1, 2, 3],
        constraint_segments: vec![],
    };
    let mut m2 = generate_cdt_2d(
        &pslg,
        RuppertOptions {
            min_angle_deg: 20.0,
            max_edge_len: 0.35,
            max_steiner_points: 200,
        },
        |_| 0.35,
        |_| 1,
    )
    .unwrap();

    let eval_u2 = |p: [f64; 2]| -> f64 { (p[0] * p[0] + p[1] * p[1]).powf(0.35) };
    let u2_before: Vec<f64> = m2.vertices.iter().copied().map(eval_u2).collect();
    let eta2_before = zz_error_indicators_2d(&m2, &u2_before).unwrap();
    let err2_before: f64 = eta2_before.iter().map(|e| e * e).sum::<f64>().sqrt();
    let marked2 = dorfler_mark(&eta2_before, 0.5).unwrap();
    assert!(!marked2.is_empty());

    let n_before = m2.triangles.len();
    refine_mesh_2d_adaptive(&mut m2, &marked2);
    let q2_after = m2.verify_quality();
    assert!(q2_after.num_triangles > n_before);
    assert_eq!(q2_after.inverted_elements, 0);
    assert_eq!(q2_after.non_manifold_edges, 0);
    assert_eq!(q2_after.hanging_nodes, 0);
    assert!((q2_after.total_area - 1.0).abs() < 1e-9);

    let u2_after: Vec<f64> = m2.vertices.iter().copied().map(eval_u2).collect();
    let eta2_after = zz_error_indicators_2d(&m2, &u2_after).unwrap();
    let err2_after: f64 = eta2_after.iter().map(|e| e * e).sum::<f64>().sqrt();
    assert!(
        err2_after < err2_before,
        "Adaptive refinement must reduce ZZ error indicator (before={err2_before:.4e}, after={err2_after:.4e})"
    );
}

#[test]
fn v3_025_fail_closed_negative_controls() {
    // 1. Self-intersecting bowtie polygon refused
    let bowtie = [[0.0, 0.0], [1.0, 1.0], [1.0, 0.0], [0.0, 1.0]];
    assert!(matches!(
        validate_simple_polygon_2d(&bowtie),
        Err(MeshError::SelfIntersectingGeometry(_))
    ));

    // 2. Crossing internal constraint segments refused before meshing
    let crossing_pslg = Pslg2D {
        vertices: vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
        outer_boundary: vec![0, 1, 2, 3],
        constraint_segments: vec![[0, 2], [1, 3]],
    };
    assert!(matches!(
        generate_cdt_2d(&crossing_pslg, RuppertOptions::default(), |_| 1.0, |_| 1),
        Err(MeshError::SelfIntersectingGeometry(_))
    ));

    // 3. Non-finite coordinates refused
    let nan_pslg = Pslg2D {
        vertices: vec![[0.0, 0.0], [f64::NAN, 0.0], [1.0, 1.0]],
        outer_boundary: vec![0, 1, 2],
        constraint_segments: vec![],
    };
    assert!(matches!(
        generate_cdt_2d(&nan_pslg, RuppertOptions::default(), |_| 1.0, |_| 1),
        Err(MeshError::NonFiniteCoordinate(_))
    ));

    // 4. Zero-thickness layer refused in 3D extrusion
    let valid_pslg = Pslg2D {
        vertices: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        outer_boundary: vec![0, 1, 2, 3],
        constraint_segments: vec![],
    };
    let valid_2d = generate_cdt_2d(&valid_pslg, RuppertOptions::default(), |_| 1.0, |_| 1).unwrap();
    assert!(matches!(
        extrude_layered_mesh_3d(&valid_2d, &[0.0, 0.0, 1.0], |_, _, _| 1),
        Err(MeshError::DegenerateGeometry(_))
    ));

    // 5. Coplanar / zero-thickness 3D point cloud refused
    let coplanar_3d = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    assert!(matches!(
        delaunay_tetrahedralize_3d(&coplanar_3d, |_| 1),
        Err(MeshError::DegenerateGeometry(_))
    ));
}
