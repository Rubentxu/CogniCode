//! La identidad de un análisis: quién lo produjo, sobre qué y con qué forma.
//!
//! ## Por qué existe
//!
//! El producto persiste un snapshot del grafo y lo vuelve a servir cuando
//! las fuentes no han cambiado. Lo que el snapshot guardaba era el grafo y
//! el manifiesto de contenido; lo que no guardaba era quién lo había
//! calculado. Sin ese dato, un binario distinto —otra versión, otro commit,
//! otras capacidades— sirve el snapshot como si fuera suyo: el consumidor
//! recibe un grafo que calculó otro analizador, con otra ontología y otras
//! reglas, y nada en la respuesta lo dice.
//!
//! ## Qué es la clave
//!
//! La clave es la pregunta "¿esto sigue valiendo?" hecha comparable:
//!
//! - **qué se miró**: el workspace canónico;
//! - **quién lo miró**: el analizador —su versión, el digest de sus
//!   fuentes, su commit cuando es un build de release y sus capacidades—;
//! - **con qué forma se escribió**: el esquema del snapshot;
//! - **sobre qué ámbito**: la raíz declarada, la política de frontera y
//!   los repositorios anidados excluidos ([`ScopeFingerprint`], CGH-316).
//!
//! ## Qué NO es la clave, y por qué
//!
//! El contenido de los ficheros —qué bytes se leyeron— **no** está en la
//! clave, y no es un olvido: el snapshot guarda el manifiesto, y el
//! manifiesto ya se compara fichero a fichero cuando el producto decide si
//! el snapshot sigue valiendo. Meter aquí el mismo digest sería una segunda
//! fuente de verdad sobre los mismos bytes, y las dos se podrían separar.
//!
//! Lo mismo con la revisión del workspace analizado: el análisis es una
//! función de los bytes y del analizador, así que la revisión es redundante
//! una vez que los bytes están fijados, y pedirla sería invalidar la caché
//! en cada commit sin cambiar ninguna respuesta.

use serde::{Deserialize, Serialize};

/// El esquema del snapshot persistido.
///
/// El número dice con qué forma se escribió el fichero, y con eso decide
/// si se puede leer: un snapshot de otra forma no se decodea, y por eso no
/// se puede servir como si fuera de esta.
///
/// La v5 llega porque el símbolo ahora dice si declara un test. El snapshot
/// se escribe con bincode, que no se autodescribe: un símbolo con un campo
/// más es una forma distinta de fichero, y un snapshot escrito con la forma
/// anterior no dice nada sobre el árbol que describe. Se reconstruye, que es
/// lo que hace un snapshot de otra versión.
///
/// La v6 llega porque el analizador ahora se identifica por el digest de
/// sus fuentes ([`AnalyzerBuild::source_digest`]): la clave tiene un campo
/// más, y un snapshot de la v5 no dice qué fuentes lo calcularon.
///
/// La v7 llega porque el snapshot guarda también los ficheros que su
/// build no pudo procesar y las referencias pendientes y relaciones
/// rechazadas que declaró (CGH-260.05): todo build se persiste, tenga o
/// no huecos, y al servirlo la cobertura los nombra desde el snapshot y
/// los ficheros contra el árbol de ahora. La v6 no los lleva.
///
/// La v8 llega porque la clave distingue también el ámbito (CGH-316):
/// [`SnapshotKey`] lleva [`ScopeFingerprint`] —la raíz declarada, la
/// política de frontera y los repositorios anidados que el recorrido
/// excluyó—. Un snapshot escrito sin esa distinción no dice qué ámbito
/// leyó su build: pudo recorrer el checkout vecino entero y servirlo
/// como si fuera el proyecto preguntado. No se decodifica como un v8;
/// se reconstruye con aviso, que es lo que hace un snapshot de otra
/// forma.
pub const SNAPSHOT_SCHEMA: &str = "cognicode.graph.cache/v8";

/// La política de ámbito que esta clave declara.
///
/// Nombra la regla con la que el recorrido decidió su frontera: un
/// directorio bajo la raíz elegida que lleva su propio marcador `.git`
/// es otro repositorio y no se recorre (CGH-316). Cambiar la regla
/// cambia esta cadena, y con ella la clave: una entrada calculada con
/// la política anterior no se sirve como si tuviera la nueva.
pub const BOUNDARY_POLICY: &str = "nested-repository-boundary/v1";

/// El ámbito declarado de un análisis: qué raíces, con qué frontera y
/// qué quedó fuera por ella.
///
/// Es la respuesta comparable a «¿sobre qué alcance se calculó esto?»,
/// y viaja en la clave porque el manifiesto no puede decirla: el
/// manifiesto enumera los ficheros leídos, y un repositorio anidado que
/// apareció —o desapareció— tras el build no cambia ningún fichero del
/// ámbito declarado, pero cambia el ámbito. Sin este campo, esa
/// snapshot seguiría sirviéndose como si describiera el árbol de ahora.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeFingerprint {
    /// Las raíces declaradas, canónicas, en el orden elegido.
    ///
    /// Una selección multirraíz intencional conserva las identidades
    /// separadas: cada raíz es una entrada de esta lista, y dos
    /// selecciones distintas son dos ámbitos distintos.
    pub roots: Vec<String>,
    /// La política de frontera aplicada ([`BOUNDARY_POLICY`]).
    pub policy: String,
    /// Los repositorios anidados que el recorrido excluyó, ordenados.
    ///
    /// El estado local de la frontera en el momento del build: si un
    /// checkout vecino llega después, esta lista es lo que cambia, y la
    /// clave deja de servir la respuesta de un ámbito que ya no es el
    /// declarado.
    pub excluded_repositories: Vec<String>,
}

impl ScopeFingerprint {
    /// El ámbito de unas raíces con unas exclusiones ya decididas.
    ///
    /// Función pura sobre datos ya observados: quien recorre la
    /// frontera es el que trae la lista, y la lista ordenada y sin
    /// duplicados es lo que hace la clave comparable entre dos
    /// recorridos del mismo árbol.
    pub fn new(
        roots: impl IntoIterator<Item = String>,
        excluded_repositories: impl IntoIterator<Item = String>,
    ) -> Self {
        let mut roots: Vec<String> = roots.into_iter().collect();
        roots.sort();
        roots.dedup();
        let mut excluded_repositories: Vec<String> = excluded_repositories.into_iter().collect();
        excluded_repositories.sort();
        excluded_repositories.dedup();
        Self {
            roots,
            policy: BOUNDARY_POLICY.to_string(),
            excluded_repositories,
        }
    }
}

impl Default for ScopeFingerprint {
    /// El ámbito vacío: sin raíces declaradas y sin exclusiones.
    ///
    /// Solo para leer claves anteriores a la v8 desde un formato
    /// autodescriptivo, donde un campo ausente se lee como este valor.
    /// Ninguna clave vigente se construye con él: una clave sin ámbito
    /// declarado no describe ningún análisis.
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            policy: BOUNDARY_POLICY.to_string(),
            excluded_repositories: Vec::new(),
        }
    }
}

/// El digest sha256 de las fuentes con las que se construyó el analizador.
///
/// Lo calcula el build script sobre los ficheros que deciden lo que el
/// analizador calcula —su código, sus manifiestos, sus catálogos y los de
/// los crates con los que se compila—. Dos builds de código distinto no lo
/// comparten aunque estén en el mismo commit.
pub const ANALYZER_SOURCE_DIGEST: &str = env!("COGNICODE_ANALYZER_SOURCE_DIGEST");

/// El commit del que se construyó el analizador, cuando es un build de
/// release hecho desde un checkout.
///
/// Un build de desarrollo no lo incrusta: el commit no cambia ningún byte
/// del analizador —eso lo dice [`ANALYZER_SOURCE_DIGEST`]—, y vigilar los
/// refs de git recompilaba el core en cada commit.
pub const ANALYZER_COMMIT: Option<&str> = match option_env!("COGNICODE_ANALYZER_COMMIT") {
    Some(sha) if !sha.is_empty() => Some(sha),
    _ => None,
};

/// El analizador que produce un análisis.
///
/// Es la identidad del **proveedor**: el crate que calcula el grafo. No
/// es la del consumidor que pregunta, que no dice nada sobre cómo se
/// calculó la respuesta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalyzerBuild {
    /// La versión del crate que hace el análisis.
    pub version: String,
    /// El commit exacto del que se construyó, cuando se pudo saber.
    ///
    /// `None` en un build de desarrollo, y en uno de release hecho fuera de
    /// un checkout —un tarball, por ejemplo—. Es un hecho, no un hueco: el
    /// binario no tiene de dónde saberlo, y lo que distingue a dos builds
    /// es [`AnalyzerBuild::source_digest`].
    pub commit: Option<String>,
    /// Las capacidades con las que se construyó, ordenadas.
    ///
    /// Las capacidades son parte de la identidad porque cambian lo que el
    /// analizador puede ver: un binario con una capacidad activa y otro sin
    /// ella no calculan lo mismo sobre los mismos bytes.
    pub features: Vec<String>,
    /// El digest de las fuentes con las que se construyó
    /// ([`ANALYZER_SOURCE_DIGEST`]).
    ///
    /// Es lo que distingue dos builds del mismo commit con código distinto:
    /// un árbol con cambios sin commit es otro analizador.
    pub source_digest: String,
}

impl AnalyzerBuild {
    /// La identidad del analizador que está en ejecución.
    pub fn current() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").to_string(),
            commit: ANALYZER_COMMIT.map(str::to_string),
            features: enabled_features(),
            source_digest: ANALYZER_SOURCE_DIGEST.to_string(),
        }
    }
}

/// Las capacidades con las que se compiló el analizador.
///
/// La lista es explícita porque el lenguaje no deja preguntar en tiempo de
/// ejecución qué features se activaron. Cada nombre está declarado en
/// `Cargo.toml`: si se borra una feature de ahí, el `cfg!` deja de existir
/// y el compilador lo dice. Si se **añade** una feature y no se nombra
/// aquí, un contrato de CI se pone rojo —un analizador que no declara su
/// capacidad no se puede identificar—.
fn enabled_features() -> Vec<String> {
    let mut features: Vec<String> = Vec::new();
    if cfg!(feature = "contract-store") {
        features.push("contract-store".to_string());
    }
    if cfg!(feature = "evidence-cli-ladybug") {
        features.push("evidence-cli-ladybug".to_string());
    }
    if cfg!(feature = "evidence-kernel") {
        features.push("evidence-kernel".to_string());
    }
    if cfg!(feature = "ownership") {
        features.push("ownership".to_string());
    }
    if cfg!(feature = "persistence") {
        features.push("persistence".to_string());
    }
    if cfg!(feature = "program-analysis-server") {
        features.push("program-analysis-server".to_string());
    }
    if cfg!(feature = "test-support") {
        features.push("test-support".to_string());
    }
    features.sort();
    features
}

/// La identidad de un análisis.
///
/// Es un valor: dos claves iguales describen el mismo análisis, y se
/// comparan con `==`. No tiene identidad propia —no hay dos claves
/// distintas del mismo análisis— porque no hay ningún otro sitio donde
/// crearla.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotKey {
    /// El workspace canónico: qué se miró.
    pub workspace: String,
    /// El analizador: quién lo miró.
    pub analyzer: AnalyzerBuild,
    /// El esquema del snapshot: con qué forma se escribió.
    pub schema: String,
    /// El ámbito declarado: sobre qué alcance se calculó (CGH-316).
    ///
    /// `#[serde(default)]` solo para que una clave anterior a la v8
    /// siga leyéndose en un formato autodescriptivo; el snapshot
    /// binario no lo usa —su esquema lo rechaza antes de decodificar—.
    #[serde(default)]
    pub scope: ScopeFingerprint,
}

impl SnapshotKey {
    /// Construye una clave.
    ///
    /// Función pura: los mismos datos producen la misma clave, y la clave
    /// no depende de nada que no sea un dato. No lee el disco, no llama al
    /// reloj y no pregunta al sistema: quien construye la clave es el que
    /// trae los datos.
    pub fn new(
        workspace: impl Into<String>,
        analyzer: AnalyzerBuild,
        schema: impl Into<String>,
    ) -> Self {
        let workspace: String = workspace.into();
        let scope = ScopeFingerprint::new(
            std::iter::once(workspace.clone()),
            std::iter::empty::<String>(),
        );
        Self {
            workspace,
            analyzer,
            schema: schema.into(),
            scope,
        }
    }

    /// Esta clave, sobre el ámbito observado en el árbol.
    ///
    /// El ámbito por defecto de [`SnapshotKey::new`] declara la raíz y
    /// ninguna exclusión: es la clave de quien no recorrió la frontera.
    /// Quien sí la recorrió —el que guarda y el que compare— pone aquí
    /// el ámbito que el recorrido decidió, y desde ese momento dos
    /// ámbitos distintos son dos claves distintas.
    pub fn with_scope(mut self, scope: ScopeFingerprint) -> Self {
        self.scope = scope;
        self
    }

    /// La clave del análisis que produce el analizador de ahora, sobre el
    /// workspace dado.
    pub fn for_current_analyzer(workspace: impl Into<String>) -> Self {
        Self::new(workspace, AnalyzerBuild::current(), SNAPSHOT_SCHEMA)
    }

    /// ¿El otro análisis lo produjo el mismo analizador, sobre el mismo
    /// workspace, con el mismo esquema y sobre el mismo ámbito?
    ///
    /// Es la pregunta que decide si un snapshot puede servir **antes**
    /// de comprobar sus fuentes. El contenido no se compara aquí: lo
    /// compara el manifiesto, que ya está en el snapshot y que se revisa
    /// fichero a fichero. El ámbito sí se compara aquí: una entrada
    /// calculada recorriendo el checkout vecino no describe el árbol
    /// acotado de ahora, aunque cada fichero de ambas listas coincida.
    pub fn same_producer_as(&self, other: &SnapshotKey) -> bool {
        self.same_analyzer_as(other) && self.scope == other.scope
    }

    /// ¿Lo produjo el mismo analizador, sobre el mismo workspace y con
    /// el mismo esquema —sin preguntar por el ámbito—?
    ///
    /// Es la pregunta de la caché legada ([`inspect_legacy`]): lo que
    /// distingue un fichero anterior a la clave de uno escrito por este
    /// analizador es el productor, no el alcance que leyó. Servir esa
    /// entrada es otra pregunta, y la responde
    /// [`SnapshotKey::same_producer_as`] —con el ámbito—, que es la que
    /// guarda el snapshot.
    ///
    /// [`inspect_legacy`]: crate::application::revision_snapshots::inspect_legacy
    pub fn same_analyzer_as(&self, other: &SnapshotKey) -> bool {
        self.workspace == other.workspace
            && self.analyzer == other.analyzer
            && self.schema == other.schema
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyzer(version: &str) -> AnalyzerBuild {
        AnalyzerBuild {
            version: version.to_string(),
            commit: Some("abc1234".to_string()),
            features: vec!["persistence".to_string()],
            source_digest: "0".repeat(64),
        }
    }

    #[test]
    fn the_same_data_produces_the_same_key() {
        let a = SnapshotKey::new("/ws", analyzer("1.0.0"), "schema");
        let b = SnapshotKey::new("/ws", analyzer("1.0.0"), "schema");
        assert_eq!(a, b);
        assert!(a.same_producer_as(&b));
    }

    #[test]
    fn another_version_is_another_key() {
        let a = SnapshotKey::new("/ws", analyzer("1.0.0"), "schema");
        let b = SnapshotKey::new("/ws", analyzer("1.0.1"), "schema");
        assert_ne!(a, b);
        assert!(!a.same_producer_as(&b));
    }

    #[test]
    fn another_commit_is_another_key() {
        let mut other = analyzer("1.0.0");
        other.commit = Some("def5678".to_string());
        let a = SnapshotKey::new("/ws", analyzer("1.0.0"), "schema");
        let b = SnapshotKey::new("/ws", other, "schema");
        assert!(!a.same_producer_as(&b));
    }

    #[test]
    fn another_source_is_another_key() {
        let mut other = analyzer("1.0.0");
        other.source_digest = "1".repeat(64);
        let a = SnapshotKey::new("/ws", analyzer("1.0.0"), "schema");
        let b = SnapshotKey::new("/ws", other, "schema");
        assert!(
            !a.same_producer_as(&b),
            "el mismo commit con otro código es otro analizador"
        );
    }

    #[test]
    fn another_capability_set_is_another_key() {
        let mut other = analyzer("1.0.0");
        other.features.push("ownership".to_string());
        let a = SnapshotKey::new("/ws", analyzer("1.0.0"), "schema");
        let b = SnapshotKey::new("/ws", other, "schema");
        assert!(!a.same_producer_as(&b));
    }

    #[test]
    fn another_workspace_is_another_key() {
        let a = SnapshotKey::new("/ws-a", analyzer("1.0.0"), "schema");
        let b = SnapshotKey::new("/ws-b", analyzer("1.0.0"), "schema");
        assert!(!a.same_producer_as(&b));
    }

    #[test]
    fn another_schema_is_another_key() {
        let a = SnapshotKey::new("/ws", analyzer("1.0.0"), "schema-a");
        let b = SnapshotKey::new("/ws", analyzer("1.0.0"), "schema-b");
        assert!(!a.same_producer_as(&b));
    }

    #[test]
    fn a_changed_boundary_is_another_key() {
        let a = SnapshotKey::new("/ws", analyzer("1.0.0"), "schema");
        let b = a.clone().with_scope(ScopeFingerprint::new(
            ["/ws".to_string()],
            ["/ws/wt/neighbour".to_string()],
        ));
        assert_ne!(a, b);
        assert!(
            !a.same_producer_as(&b),
            "un ámbito que excluye un checkout vecino no es el mismo análisis que el que lo recorrió"
        );
    }

    #[test]
    fn a_changed_scope_policy_is_another_key() {
        let a = SnapshotKey::new("/ws", analyzer("1.0.0"), "schema");
        let mut scope = a.scope.clone();
        scope.policy = "nested-repository-boundary/v2".to_string();
        let b = a.clone().with_scope(scope);
        assert!(
            !a.same_producer_as(&b),
            "cambiar la política de ámbito invalida las entradas afectadas"
        );
    }

    #[test]
    fn the_default_scope_declares_the_workspace_and_no_exclusions() {
        let a = SnapshotKey::new("/ws", analyzer("1.0.0"), "schema");
        let b = a.clone().with_scope(ScopeFingerprint::new(
            ["/ws".to_string()],
            std::iter::empty::<String>(),
        ));
        assert_eq!(a, b);
        assert!(a.same_producer_as(&b));
    }

    #[test]
    fn another_declared_root_is_another_scope() {
        let parent = SnapshotKey::new("/ws", analyzer("1.0.0"), "schema");
        let multi = parent.clone().with_scope(ScopeFingerprint::new(
            ["/ws".to_string(), "/ws/wt/neighbour".to_string()],
            std::iter::empty::<String>(),
        ));
        assert!(
            !parent.same_producer_as(&multi),
            "una selección multirraíz intencional no comparte identidad con la de una sola raíz"
        );
    }

    #[test]
    fn the_capabilities_are_declared_in_a_stable_order() {
        let features = enabled_features();
        let mut sorted = features.clone();
        sorted.sort();
        assert_eq!(features, sorted);
        assert!(
            !features.is_empty(),
            "un analizador sin ninguna capacidad declarada no se puede identificar"
        );
    }

    #[test]
    fn the_analyzer_names_its_own_version() {
        let current = AnalyzerBuild::current();
        assert_eq!(current.version, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn the_analyzer_declares_a_digest_of_its_source() {
        let digest = AnalyzerBuild::current().source_digest;
        assert_eq!(digest.len(), 64, "un sha256 en hex: {digest}");
        assert!(
            digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "un sha256 en hex: {digest}"
        );
    }
}
