import React from 'react';
import {
  evaluateEnvelopeStatus,
  getPhysicsTransparencySpec,
  hasBuildSuccessEpistemicBundle,
} from './physicsTransparencyModel.mjs';

export type StudioLabId = 'silicon' | 'logic' | 'soc' | 'board' | 'quantum' | 'multiphysics';
export type ValidationTierId =
  | 'MODEL_PREDICTED_PRE_HARDWARE'
  | 'HARDWARE_CALIBRATED'
  | 'PHYSICALLY_QUALIFIED';

export interface BuildSuccessEpistemicBundle {
  buildSuccessPct: number;
  validationTier: ValidationTierId;
  totalTrials: number;
  wilson95LowerPct: number;
  wilson95UpperPct: number;
  unmodeledRiskCount: number;
}

export interface PhysicsTransparencyCardProps {
  labId: StudioLabId;
  executionProfile?: string;
  validationTier?: ValidationTierId;
  telemetry?: Record<string, number | undefined>;
  defaultOpen?: boolean;
  buildSuccess?: BuildSuccessEpistemicBundle | null;
}

const TIER_STYLES: Record<
  ValidationTierId,
  { bg: string; border: string; text: string; shortLabel: string }
> = {
  MODEL_PREDICTED_PRE_HARDWARE: {
    bg: 'rgba(245, 158, 11, 0.16)',
    border: 'rgba(245, 158, 11, 0.55)',
    text: '#fde68a',
    shortLabel: 'MODEL_PREDICTED_PRE_HARDWARE',
  },
  HARDWARE_CALIBRATED: {
    bg: 'rgba(56, 189, 248, 0.16)',
    border: 'rgba(56, 189, 248, 0.55)',
    text: '#bae6fd',
    shortLabel: 'HARDWARE_CALIBRATED',
  },
  PHYSICALLY_QUALIFIED: {
    bg: 'rgba(34, 197, 94, 0.16)',
    border: 'rgba(34, 197, 94, 0.55)',
    text: '#bbf7d0',
    shortLabel: 'PHYSICALLY_QUALIFIED',
  },
};

export function PhysicsTransparencyCard({
  labId,
  executionProfile,
  validationTier,
  telemetry = {},
  defaultOpen = true,
  buildSuccess = null,
}: PhysicsTransparencyCardProps): React.ReactElement {
  const spec = getPhysicsTransparencySpec(labId);
  const tier: ValidationTierId = validationTier ?? (spec.defaultValidationTier as ValidationTierId);
  const tierStyle = TIER_STYLES[tier];
  const profile = executionProfile ?? spec.defaultExecutionProfile;
  const envelope = evaluateEnvelopeStatus(labId, telemetry);
  const validBundle = buildSuccess && hasBuildSuccessEpistemicBundle(buildSuccess) ? buildSuccess : null;

  return (
    <details
      data-testid="physics-transparency-card"
      data-lab={labId}
      data-envelope-status={envelope.status}
      open={defaultOpen}
      style={{
        marginBottom: 8,
        padding: '7px 9px',
        background: '#131720',
        border:
          envelope.status === 'exceeded'
            ? '1px solid rgba(248, 113, 113, 0.65)'
            : envelope.status === 'warning'
              ? '1px solid rgba(251, 191, 36, 0.55)'
              : '1px solid rgba(148, 163, 184, 0.24)',
        borderRadius: 6,
        fontSize: 10.5,
        color: '#dbe4f0',
        lineHeight: 1.45,
      }}
    >
      <summary
        style={{
          cursor: 'pointer',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 6,
          listStyle: 'none',
          fontWeight: 700,
          color: '#f1f5f9',
          fontSize: 10.5,
          letterSpacing: '0.03em',
        }}
      >
        <span>PHYSICS &amp; ASSUMPTIONS · {spec.label.toUpperCase()}</span>
        <span
          data-testid="validation-tier-pill"
          data-tier={tier}
          style={{
            background: tierStyle.bg,
            border: `1px solid ${tierStyle.border}`,
            color: tierStyle.text,
            borderRadius: 999,
            padding: '1px 6px',
            fontSize: 9,
            fontFamily: 'monospace',
            fontWeight: 700,
            whiteSpace: 'nowrap',
          }}
        >
          {tierStyle.shortLabel}
        </span>
      </summary>

      <div style={{ marginTop: 6, display: 'flex', flexDirection: 'column', gap: 5 }}>
        <div data-testid="transparency-equations">
          <div style={{ color: '#94a3b8', fontSize: 9.5, textTransform: 'uppercase' }}>
            Active Governing Equations
          </div>
          <div style={{ color: '#93c5fd', fontFamily: 'monospace', fontSize: 10 }}>
            {spec.governingEquations}
          </div>
          <div style={{ color: '#94a3b8', fontSize: 9.5 }}>{spec.modelOrder}</div>
        </div>

        <div data-testid="transparency-envelope" style={{ fontFamily: 'monospace', fontSize: 9.8 }}>
          <span style={{ color: '#94a3b8' }}>Profile: </span>
          <b data-testid="transparency-exec-profile" style={{ color: '#e2e8f0' }}>
            {profile}
          </b>
          <div style={{ color: '#cbd5e1', marginTop: 2 }}>
            {spec.operatingEnvelope
              .map((b: { label: string; min: number; max: number; unit: string }) => `${b.label} [${b.min}..${b.max} ${b.unit}]`)
              .join(' · ')}
          </div>
          {envelope.warnings.length > 0 && (
            <div
              data-testid="envelope-warning-badge"
              style={{
                marginTop: 3,
                padding: '2px 5px',
                borderRadius: 4,
                background:
                  envelope.status === 'exceeded'
                    ? 'rgba(239, 68, 68, 0.2)'
                    : 'rgba(245, 158, 11, 0.2)',
                border:
                  envelope.status === 'exceeded'
                    ? '1px solid rgba(248, 113, 113, 0.6)'
                    : '1px solid rgba(251, 191, 36, 0.55)',
                color: envelope.status === 'exceeded' ? '#fca5a5' : '#fde68a',
                fontSize: 9.5,
              }}
            >
              {envelope.status === 'exceeded' ? 'ENVELOPE EXCEEDED: ' : 'ENVELOPE WARNING: '}
              {envelope.warnings.join(' | ')}
            </div>
          )}
        </div>

        {validBundle && (
          <div
            data-testid="build-success-epistemic-bundle"
            style={{
              padding: '4px 6px',
              borderRadius: 4,
              background: 'rgba(14, 165, 233, 0.12)',
              border: '1px solid rgba(56, 189, 248, 0.4)',
              fontFamily: 'monospace',
              fontSize: 9.5,
              color: '#e0f2fe',
            }}
          >
            Build Success <b>{validBundle.buildSuccessPct.toFixed(1)}%</b> · Wilson 95% [
            {validBundle.wilson95LowerPct.toFixed(1)}%, {validBundle.wilson95UpperPct.toFixed(1)}%]
            · n={validBundle.totalTrials} · {validBundle.validationTier} ·{' '}
            {validBundle.unmodeledRiskCount} unmodeled risk(s)
          </div>
        )}

        <div data-testid="transparency-unmodeled-risks">
          <div style={{ color: '#fbbf24', fontSize: 9.5, fontWeight: 700 }}>
            Unmodeled Risks ({spec.unmodeledRisks.length})
          </div>
          <ul style={{ margin: '2px 0 0', paddingLeft: 15, color: '#cbd5e1', fontSize: 9.5 }}>
            {spec.unmodeledRisks.map((risk: string) => (
              <li key={risk}>{risk}</li>
            ))}
          </ul>
        </div>

        <div
          style={{
            display: 'flex',
            flexWrap: 'wrap',
            gap: 8,
            fontSize: 9.5,
            fontFamily: 'monospace',
            borderTop: '1px solid rgba(148, 163, 184, 0.16)',
            paddingTop: 4,
          }}
        >
          <a
            data-testid="transparency-spec-link"
            href={`#/${spec.specPath}`}
            title={spec.specPath}
            style={{ color: '#7dd3fc', textDecoration: 'none' }}
          >
            Spec: {spec.specPath.split('/').pop()}
          </a>
          <a
            data-testid="transparency-scorecard-link"
            href={`#/${spec.scorecardPath}`}
            title={spec.scorecardPath}
            style={{ color: '#a5b4fc', textDecoration: 'none' }}
          >
            Scorecard: VERIFICATION_STATUS.md
          </a>
        </div>
      </div>
    </details>
  );
}
