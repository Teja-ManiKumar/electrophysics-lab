import React, { useEffect, useState } from 'react';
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
    bg: 'var(--ep-warn-soft)',
    border: 'var(--ep-warn-border)',
    text: 'var(--ep-warn-text)',
    shortLabel: 'MODEL_PREDICTED_PRE_HARDWARE',
  },
  HARDWARE_CALIBRATED: {
    bg: 'var(--ep-accent-soft)',
    border: 'var(--ep-accent-border)',
    text: 'var(--ep-accent-text)',
    shortLabel: 'HARDWARE_CALIBRATED',
  },
  PHYSICALLY_QUALIFIED: {
    bg: 'var(--ep-ok-soft)',
    border: 'var(--ep-ok-border)',
    text: 'var(--ep-ok)',
    shortLabel: 'PHYSICALLY_QUALIFIED',
  },
};

export function PhysicsTransparencyCard({
  labId,
  executionProfile,
  validationTier,
  telemetry = {},
  defaultOpen = false,
  buildSuccess = null,
}: PhysicsTransparencyCardProps): React.ReactElement {
  const [expanded, setExpanded] = useState(defaultOpen);
  useEffect(() => {
    setExpanded(defaultOpen);
  }, [labId, defaultOpen]);
  const spec = getPhysicsTransparencySpec(labId);
  const tier: ValidationTierId = validationTier ?? (spec.defaultValidationTier as ValidationTierId);
  const tierStyle = TIER_STYLES[tier];
  const profile = executionProfile ?? spec.defaultExecutionProfile;
  const envelope = evaluateEnvelopeStatus(labId, telemetry);
  const validBundle = buildSuccess && hasBuildSuccessEpistemicBundle(buildSuccess) ? buildSuccess : null;

  const borderColor =
    envelope.status === 'exceeded'
      ? 'var(--ep-err-border)'
      : envelope.status === 'warning'
        ? 'var(--ep-warn-border)'
        : 'rgba(245, 158, 11, 0.28)';

  return (
    <details
      key={labId}
      data-testid="physics-transparency-card"
      data-lab={labId}
      data-envelope-status={envelope.status}
      className="ep-transparency-card"
      open={expanded}
      onToggle={(e) => setExpanded(e.currentTarget.open)}
      style={{
        marginBottom: 10,
        padding: '7px 9px',
        background: 'var(--ep-bg-elevated)',
        border: `1px solid ${borderColor}`,
        borderLeft: `3px solid ${envelope.status === 'exceeded' ? 'var(--ep-err)' : 'var(--ep-warn)'}`,
        borderRadius: 'var(--ep-radius-md)',
        fontSize: 11,
        color: 'var(--ep-text-primary)',
        lineHeight: 1.4,
        boxSizing: 'border-box',
      }}
    >
      <summary
        style={{
          display: 'flex',
          flexDirection: 'column',
          gap: 4,
          outline: 'none',
        }}
      >
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 6,
            minWidth: 0,
          }}
        >
          <span
            data-testid="validation-tier-pill"
            data-tier={tier}
            className="ep-mono-num"
            style={{
              background: tierStyle.bg,
              border: `1px solid ${tierStyle.border}`,
              color: tierStyle.text,
              borderRadius: 999,
              padding: '2px 7px',
              fontSize: 9,
              fontWeight: 600,
              whiteSpace: 'nowrap',
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              maxWidth: 'calc(100% - 62px)',
              letterSpacing: '0.02em',
            }}
          >
            {tierStyle.shortLabel}
          </span>
          <span
            className="ep-tc-toggle"
            style={{
              color: 'var(--ep-text-secondary)',
              fontSize: 10,
              fontWeight: 500,
              whiteSpace: 'nowrap',
              flexShrink: 0,
            }}
          />
        </div>

        <div
          data-testid="transparency-equations"
          title={spec.governingEquations}
          className="ep-mono-num"
          style={{
            color: 'var(--ep-accent-text)',
            fontSize: 10,
            whiteSpace: 'nowrap',
            overflow: 'hidden',
            textOverflow: 'ellipsis',
          }}
        >
          {spec.governingEquations}
        </div>
      </summary>

      {envelope.warnings.length > 0 && (
        <div
          data-testid="envelope-warning-badge"
          className="ep-envelope-banner"
          style={{
            marginTop: 7,
            background:
              envelope.status === 'exceeded'
                ? 'var(--ep-err-soft)'
                : 'var(--ep-warn-soft)',
            border:
              envelope.status === 'exceeded'
                ? '1px solid var(--ep-err-border)'
                : '1px solid var(--ep-warn-border)',
            color: envelope.status === 'exceeded' ? 'var(--ep-err)' : 'var(--ep-warn-text)',
          }}
        >
          {envelope.status === 'exceeded' ? 'ENVELOPE EXCEEDED: ' : 'ENVELOPE WARNING: '}
          {envelope.warnings.join(' | ')}
        </div>
      )}

      <div style={{ marginTop: 8, display: 'flex', flexDirection: 'column', gap: 7 }}>
        <div>
          <div style={{ color: 'var(--ep-text-muted)', fontSize: 9.5, fontWeight: 600, letterSpacing: '0.05em', textTransform: 'uppercase' }}>
            {spec.label} · Model Order
          </div>
          <div style={{ color: 'var(--ep-text-secondary)', fontSize: 10.5, marginTop: 2, lineHeight: 1.4 }}>
            {spec.modelOrder}
          </div>
        </div>

        <div data-testid="transparency-envelope" className="ep-mono-num" style={{ fontSize: 10 }}>
          <span style={{ color: 'var(--ep-text-muted)' }}>Profile: </span>
          <b data-testid="transparency-exec-profile" style={{ color: 'var(--ep-text-primary)' }}>
            {profile}
          </b>
          <div style={{ color: 'var(--ep-text-secondary)', marginTop: 3, lineHeight: 1.45 }}>
            {spec.operatingEnvelope
              .map((b: { label: string; min: number; max: number; unit: string }) => `${b.label} [${b.min}..${b.max} ${b.unit}]`)
              .join(' · ')}
          </div>
        </div>

        {validBundle && (
          <div
            data-testid="build-success-epistemic-bundle"
            className="ep-mono-num"
            style={{
              padding: '6px 8px',
              borderRadius: 'var(--ep-radius-sm)',
              background: 'var(--ep-accent-soft)',
              border: '1px solid var(--ep-accent-border)',
              fontSize: 10,
              color: 'var(--ep-accent-text)',
              lineHeight: 1.4,
            }}
          >
            Build Success <b>{validBundle.buildSuccessPct.toFixed(1)}%</b> · Wilson 95% [
            {validBundle.wilson95LowerPct.toFixed(1)}%, {validBundle.wilson95UpperPct.toFixed(1)}%]
            · n={validBundle.totalTrials} · {validBundle.validationTier} ·{' '}
            {validBundle.unmodeledRiskCount} unmodeled risk(s)
          </div>
        )}

        <div data-testid="transparency-unmodeled-risks">
          <div style={{ color: 'var(--ep-warn)', fontSize: 10, fontWeight: 600 }}>
            Unmodeled Risks ({spec.unmodeledRisks.length})
          </div>
          <ul style={{ margin: '3px 0 0', paddingLeft: 16, color: 'var(--ep-text-secondary)', fontSize: 10.5, lineHeight: 1.45 }}>
            {spec.unmodeledRisks.map((risk: string) => (
              <li key={risk}>{risk}</li>
            ))}
          </ul>
        </div>

        <div
          className="ep-mono-num"
          style={{
            display: 'flex',
            flexWrap: 'wrap',
            gap: 10,
            fontSize: 10,
            borderTop: '1px solid var(--ep-border-hairline)',
            paddingTop: 6,
          }}
        >
          <a
            data-testid="transparency-spec-link"
            href={`#/${spec.specPath}`}
            title={spec.specPath}
            style={{ color: 'var(--ep-accent)', textDecoration: 'none' }}
          >
            Spec: {spec.specPath.split('/').pop()}
          </a>
          <a
            data-testid="transparency-scorecard-link"
            href={`#/${spec.scorecardPath}`}
            title={spec.scorecardPath}
            style={{ color: 'var(--ep-accent-text)', textDecoration: 'none' }}
          >
            Scorecard: VERIFICATION_STATUS.md
          </a>
        </div>
      </div>
    </details>
  );
}
