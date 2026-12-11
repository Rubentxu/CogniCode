//! `cognicode-core::refactor::proposal` — lo que el preview emite y
//! persiste (TASK-220).
//!
//! La guarda «el workspace cambió desde el preview» solo puede saltar
//! si el digest que `apply` comprueba fue calculado EN el momento del
//! preview y viajó hasta el apply sin recalcularse. Lo mismo vale para
//! la ventana del token: si el CLI acuñara el token en el momento del
//! apply con `Utc::now()`, ningún token caducaría nunca.
//!
//! [`RefactorProposal`] es ese registro: el plan al que pertenece (por
//! id y digest), el estado del workspace que el preview vio, y el
//! token acuñado al emitirla. El CLI la persiste junto al plan en el
//! preview y la lee en el apply; `apply` sigue recalculando el estado
//! ACTUAL y comparándolo con el que trae la proposal — eso sí es la
//! guarda, no una tautología.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

use super::apply::{ApplyError, AuthorizationToken};
use super::plan::{PlanIoError, PlanIoResult, RefactorPlan};
use super::preview::RefactorPreview;

/// Versión del esquema del documento persistido. Cambiarla es un
/// contrato publicado: exige compatibilidad o deprecación explícita.
///
/// v2 (CGH-225) changes what `workspace_state_digest` covers: v1
/// hashed the post-replacement bytes, which let a change inside the
/// replaced range survive the consent; v2 hashes the prepared
/// originals. A v1 proposal therefore cannot keep authorizing —
/// `load_proposal_from_file` rejects it explicitly and the operator
/// must run a new preview and consent again. Apply never upgrades
/// or regenerates a proposal.
pub const PROPOSAL_SCHEMA_VERSION: &str = "cognicode.refactor.proposal/v2";

/// La proposal del preview: el plan que propone, el estado que vio y
/// el consentimiento que se acuñó para ella.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefactorProposal {
    pub schema_version: String,
    pub plan_id: Uuid,
    pub plan_digest: String,
    pub workspace_state_digest: String,
    pub token: AuthorizationToken,
}

impl RefactorProposal {
    /// Emite la proposal de un plan desde el preview YA preparado.
    /// El digest de estado es el que el preview calculó sobre los
    /// originales que leyó y mostró: emitir no relee otra versión
    /// del workspace (CGH-225). El token se acuña en el momento de
    /// emisión: su ventana de una hora corre desde aquí, no desde
    /// el apply.
    pub fn issue(plan: &RefactorPlan, preview: &RefactorPreview) -> Self {
        Self {
            schema_version: PROPOSAL_SCHEMA_VERSION.to_string(),
            plan_id: plan.id,
            plan_digest: plan.digest.clone(),
            workspace_state_digest: preview.workspace_state_digest.clone(),
            token: AuthorizationToken {
                value: format!("cgt-{}", Uuid::new_v4()),
                created_at: Utc::now(),
            },
        }
    }

    /// La proposal habla de ESTE plan: mismo id y mismo digest. Una
    /// proposal de otro plan — o de una versión anterior del mismo —
    /// no autoriza nada.
    pub fn matches_plan(&self, plan: &RefactorPlan) -> bool {
        self.plan_id == plan.id && self.plan_digest == plan.digest
    }

    /// El token que `apply` comprobará: el creado por esta proposal,
    /// con su `created_at`, y el valor que el operador devolvió por el
    /// canal separado. Si el valor no es el emitido, no es el
    /// consentimiento de esta proposal.
    pub fn authorization_token(
        &self,
        out_of_band_value: &str,
    ) -> Result<AuthorizationToken, ApplyError> {
        if out_of_band_value != self.token.value {
            return Err(ApplyError::AuthorizationInvalid);
        }
        Ok(AuthorizationToken {
            value: self.token.value.clone(),
            created_at: self.token.created_at,
        })
    }
}

/// Persiste la proposal junto al plan: el apply la leerá de ahí.
pub fn save_proposal_to_file(proposal: &RefactorProposal, path: &Path) -> PlanIoResult<()> {
    let bytes = serde_json::to_vec_pretty(proposal).map_err(PlanIoError::Parse)?;
    std::fs::write(path, bytes).map_err(PlanIoError::Io)?;
    Ok(())
}

/// Carga la proposal persistida junto al plan. Una versión de
/// esquema distinta de la vigente es un rechazo explícito
/// (`SchemaVersionMismatch`): la proposal es incompatible y exige
/// un nuevo preview y consentimiento; nunca se actualiza en
/// silencio ni se regenera en el apply (CGH-225, AC-3).
pub fn load_proposal_from_file(path: &Path) -> PlanIoResult<RefactorProposal> {
    let bytes = std::fs::read(path).map_err(PlanIoError::Io)?;
    if bytes.is_empty() {
        return Err(PlanIoError::Empty);
    }
    let proposal: RefactorProposal = serde_json::from_slice(&bytes).map_err(PlanIoError::Parse)?;
    if proposal.schema_version != PROPOSAL_SCHEMA_VERSION {
        return Err(PlanIoError::SchemaVersionMismatch {
            found: proposal.schema_version.clone(),
            expected: PROPOSAL_SCHEMA_VERSION.to_string(),
        });
    }
    Ok(proposal)
}

/// La ruta convencional de la proposal de un plan: junto a él, con el
/// mismo nombre. `plan.json` -> `plan.proposal.json`.
pub fn proposal_path_for(plan_path: &Path) -> std::path::PathBuf {
    plan_path.with_extension("proposal.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::analysis_basis::AnalysisBasis;
    use crate::refactor::plan::{PlannedEdit, build_plan};
    use tempfile::TempDir;

    fn plan_for(tmp: &TempDir) -> RefactorPlan {
        let file = tmp.path().join("a.rs");
        std::fs::write(&file, "hello world\n").expect("write");
        build_plan(
            tmp.path().to_path_buf(),
            AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
            vec![file.clone()],
            vec![PlannedEdit {
                file,
                byte_range: 6..11,
                replacement: "safe".to_string(),
                deterministic: true,
            }],
            vec![],
            vec![],
        )
        .expect("build plan")
    }

    fn issue_for(tmp: &TempDir, plan: &RefactorPlan) -> RefactorProposal {
        let preview =
            crate::refactor::preview::render_preview(plan, tmp.path()).expect("render preview");
        RefactorProposal::issue(plan, &preview)
    }

    /// El digest de la proposal es el mismo que publica el preview:
    /// el preparado, no una relectura.
    #[test]
    fn the_proposal_digest_is_the_one_the_preview_publishes() {
        let tmp = TempDir::new().unwrap();
        let plan = plan_for(&tmp);
        let preview =
            crate::refactor::preview::render_preview(&plan, tmp.path()).expect("render preview");
        let proposal = RefactorProposal::issue(&plan, &preview);
        assert_eq!(
            proposal.workspace_state_digest,
            preview.workspace_state_digest
        );
    }

    /// CGH-225 AC-2 — issuing does not reread the workspace: a change
    /// after the preview was prepared does not enter the proposal.
    /// The apply will refuse it against this digest, which is the
    /// point of carrying the prepared state to the emission.
    #[test]
    fn issuing_does_not_reread_a_workspace_that_changed_after_the_preview() {
        let tmp = TempDir::new().unwrap();
        let plan = plan_for(&tmp);
        let preview =
            crate::refactor::preview::render_preview(&plan, tmp.path()).expect("render preview");

        std::fs::write(tmp.path().join("a.rs"), "hello other\n").expect("mutate after preview");
        let proposal = RefactorProposal::issue(&plan, &preview);
        assert_eq!(
            proposal.workspace_state_digest, preview.workspace_state_digest,
            "the proposal carries the prepared state, not a reread"
        );
    }

    /// CGH-225 AC-3 — the v1 contract (digest over post-replacement
    /// bytes) no longer authorizes: a v1 proposal is rejected at
    /// load with an explicit schema mismatch.
    #[test]
    fn a_v1_proposal_is_rejected_at_load() {
        let tmp = TempDir::new().unwrap();
        let plan = plan_for(&tmp);
        let mut proposal = issue_for(&tmp, &plan);
        proposal.schema_version = "cognicode.refactor.proposal/v1".to_string();

        let path = tmp.path().join("plan.proposal.json");
        save_proposal_to_file(&proposal, &path).expect("save");
        let loaded = load_proposal_from_file(&path);
        assert!(
            matches!(
                loaded,
                Err(PlanIoError::SchemaVersionMismatch { ref found, .. })
                    if found == "cognicode.refactor.proposal/v1"
            ),
            "a v1 proposal must be rejected explicitly, got {loaded:?}"
        );
    }

    /// Roundtrip de disco: lo que se persiste es lo que se lee.
    #[test]
    fn the_proposal_roundtrips_through_the_file() {
        let tmp = TempDir::new().unwrap();
        let plan = plan_for(&tmp);
        let proposal = issue_for(&tmp, &plan);

        let path = tmp.path().join("plan.proposal.json");
        save_proposal_to_file(&proposal, &path).expect("save");
        let loaded = load_proposal_from_file(&path).expect("load");
        assert_eq!(loaded, proposal);
    }

    /// Una proposal de otro plan no autoriza nada.
    #[test]
    fn a_proposal_from_another_plan_does_not_match() {
        let tmp = TempDir::new().unwrap();
        let plan = plan_for(&tmp);
        let proposal = issue_for(&tmp, &plan);

        let other = plan_for(&tmp);
        assert!(!proposal.matches_plan(&other));
        assert!(proposal.matches_plan(&plan));
    }

    /// El token del apply es el de la proposal: el valor tiene que ser
    /// el emitido, y el `created_at` el de la emisión, no el del apply.
    #[test]
    fn the_token_applies_is_the_one_the_proposal_issued() {
        let tmp = TempDir::new().unwrap();
        let plan = plan_for(&tmp);
        let proposal = issue_for(&tmp, &plan);

        let wrong = proposal.authorization_token("otro-token");
        assert!(matches!(wrong, Err(ApplyError::AuthorizationInvalid)));

        let right = proposal
            .authorization_token(&proposal.token.value)
            .expect("the issued token is accepted");
        assert_eq!(right.created_at, proposal.token.created_at);
        assert_eq!(right.value, proposal.token.value);
    }
}
