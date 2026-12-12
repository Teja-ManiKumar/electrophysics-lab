import Lake
open Lake DSL

package «ep_formal» where
  leanOptions := #[
    ⟨`autoImplicit, false⟩,
    ⟨`relaxedAutoImplicit, false⟩
  ]

@[default_target]
lean_lib «EpFormal» where
  roots := #[`EpFormal]