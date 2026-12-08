//! Proof of each type-16 projector's projection box from its own stored bounds.
//!
//! The Decal pass projects inside the local cube `[-scale, +scale]` placed by the
//! record's position and rotation (`docs/retirement/projector-composition.md`).
//! A record carries one scalar, `source_size`. [`prove_boxes`] accepts
//! `scale = (s, s, s)` for a record only when its stored authoring AABB is exactly
//! that rotated cube: directly, or after the one authoring-frame rotation fitted
//! for the whole chunk (Horn's quaternion method on position -> AABB centre).
//! A record that fits neither gets no box and keeps a refusal.
use crate::IncludedProjector;
use glam::{DMat3, DMat4, DQuat, DVec3, DVec4};

/// How the box of one projector was proved.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectorBoxEvidence {
    /// The AABB is the rotated cube in the record's own frame.
    Direct,
    /// The AABB is the rotated cube in the chunk's fitted authoring frame.
    AuthoringFrame,
}

/// The proved projection box: the cube of `half_extent` on each local axis.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct ProjectorBox {
    pub half_extent: f64,
    pub evidence: ProjectorBoxEvidence,
}

/// Relative tolerance of the bounds check. The LIVE residual of proved records
/// is below 1e-10; the nearest unproved record is off by more than 1e-2.
const TOLERANCE: f64 = 1e-6;

struct Record {
    position: DVec3,
    centre: DVec3,
    half: DVec3,
    rotation: DMat3,
    size: f64,
}

impl Record {
    fn new(p: &IncludedProjector) -> Self {
        let lo = DVec3::from_array(p.authoring_bounds[0]);
        let hi = DVec3::from_array(p.authoring_bounds[1]);
        Self {
            position: DVec3::from_array(p.position),
            centre: (lo + hi) / 2.,
            half: (hi - lo) / 2.,
            rotation: DMat3::from_quat(DQuat::from_array(p.rotation_xyzw).normalize()),
            size: p.source_size,
        }
    }

    fn fits(&self, frame: DMat3) -> bool {
        let predicted = (frame * self.rotation).abs() * DVec3::splat(self.size);
        (predicted - self.half).abs().max_element() <= TOLERANCE * self.size.max(1.)
    }
}

/// The rotation that best maps the positions onto the centres (Horn 1987).
fn fit_frame(records: &[&Record]) -> DMat3 {
    let n = records.len() as f64;
    let pm = records.iter().map(|r| r.position).sum::<DVec3>() / n;
    let cm = records.iter().map(|r| r.centre).sum::<DVec3>() / n;
    let mut s = [[0f64; 3]; 3];
    for r in records {
        let (a, b) = (r.position - pm, r.centre - cm);
        for (i, row) in s.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell += a[i] * b[j];
            }
        }
    }
    let [[sxx, sxy, sxz], [syx, syy, syz], [szx, szy, szz]] = s;
    let horn = DMat4::from_cols(
        DVec4::new(sxx + syy + szz, syz - szy, szx - sxz, sxy - syx),
        DVec4::new(syz - szy, sxx - syy - szz, sxy + syx, szx + sxz),
        DVec4::new(szx - sxz, sxy + syx, -sxx + syy - szz, syz + szy),
        DVec4::new(sxy - syx, szx + sxz, syz + szy, -sxx - syy + szz),
    );
    // The eigenvector of the largest eigenvalue: repeated squaring of the
    // positive-shifted matrix (converges even when eigenvalues are close),
    // then its largest column.
    let shift = horn.to_cols_array().iter().map(|v| v.abs()).sum::<f64>() + 1.;
    let mut power = horn + DMat4::from_diagonal(DVec4::splat(shift));
    for _ in 0..64 {
        power = power * power;
        let scale = power.to_cols_array().iter().fold(0f64, |m, v| m.max(v.abs()));
        power = power * (1. / scale);
    }
    let v = (0..4)
        .map(|i| power.col(i))
        .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
        .expect("four columns")
        .normalize();
    DMat3::from_quat(DQuat::from_xyzw(v.y, v.z, v.w, v.x).normalize())
}

/// One entry per projector, in the same order: `Some` when its box is proved.
pub fn prove_boxes(projectors: &[IncludedProjector]) -> Vec<Option<ProjectorBox>> {
    let records: Vec<Record> = projectors.iter().map(Record::new).collect();
    let rest: Vec<&Record> = records.iter().filter(|r| !r.fits(DMat3::IDENTITY)).collect();
    // A frame fit needs three records to fix a rotation.
    let frame = (rest.len() >= 3).then(|| fit_frame(&records.iter().collect::<Vec<_>>()));
    records
        .iter()
        .map(|r| {
            if r.fits(DMat3::IDENTITY) {
                Some(ProjectorBoxEvidence::Direct)
            } else if frame.is_some_and(|f| r.fits(f)) {
                Some(ProjectorBoxEvidence::AuthoringFrame)
            } else {
                None
            }
            .map(|evidence| ProjectorBox { half_extent: r.size, evidence })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! All values are synthetic (arbitrary test geometry), not game data.
    use super::*;

    fn projector(position: DVec3, rotation: DQuat, size: f64, frame: DQuat, half_scale: DVec3) -> IncludedProjector {
        let centre = frame * position + DVec3::new(3., -2., 5.);
        let half = (DMat3::from_quat(frame) * DMat3::from_quat(rotation)).abs() * (half_scale * size);
        IncludedProjector {
            record_offset: 0,
            authoring_bounds: [(centre - half).to_array(), (centre + half).to_array()],
            unknown_header: [0; 12],
            rotation_xyzw: rotation.to_array(),
            position: position.to_array(),
            source_size: size,
            material_index: 0,
            material_path: "synthetic/decal".into(),
            unknown_tail: [0; 6],
        }
    }

    fn tilted(i: f64) -> DQuat {
        DQuat::from_euler(glam::EulerRot::XYZ, 0.3 * i, -0.7 + i, 0.2 * i)
    }

    #[test]
    fn cube_in_record_frame_is_proved_directly() {
        let p = projector(DVec3::new(1., 2., 3.), tilted(1.), 0.75, DQuat::IDENTITY, DVec3::ONE);
        let boxes = prove_boxes(&[p]);
        assert_eq!(boxes, [Some(ProjectorBox { half_extent: 0.75, evidence: ProjectorBoxEvidence::Direct })]);
    }

    #[test]
    fn cube_in_rotated_authoring_frame_is_proved_by_the_chunk_fit() {
        let frame = DQuat::from_rotation_z(0.9) * DQuat::from_rotation_x(-0.4);
        let records: Vec<_> = (0..5)
            .map(|i| {
                let i = f64::from(i);
                projector(DVec3::new(4. * i, -i * i, 2. + i), tilted(i), 0.5 + i, frame, DVec3::ONE)
            })
            .collect();
        let boxes = prove_boxes(&records);
        assert!(boxes.iter().all(|b| b.is_some_and(|b| b.evidence == ProjectorBoxEvidence::AuthoringFrame)), "{boxes:?}");
    }

    #[test]
    fn stretched_box_is_not_proved() {
        let p = projector(DVec3::ZERO, tilted(2.), 1.0, DQuat::IDENTITY, DVec3::new(1., 1., 0.4));
        assert_eq!(prove_boxes(&[p]), [None]);
    }

    #[test]
    fn rotated_frame_needs_three_records() {
        let frame = DQuat::from_rotation_y(1.1);
        let records: Vec<_> = (0..2)
            .map(|i| projector(DVec3::new(f64::from(i), 1., 0.), tilted(f64::from(i)), 1.0, frame, DVec3::ONE))
            .collect();
        assert_eq!(prove_boxes(&records), [None, None]);
    }
}
