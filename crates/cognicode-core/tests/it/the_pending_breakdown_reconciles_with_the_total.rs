//! La cobertura dice de qué están hechas las referencias pendientes.
//!
//! Un grafo real deja decenas de miles de referencias sin atar, y la
//! muestra que publica una respuesta no dice nada del resto: qué parte es
//! tratable (un trait de la biblioteca estándar, un tipo de JDK, un
//! despacho dinámico) ni por dónde empezar. La cobertura publica ahora el
//! desglose de la lista completa —por kind, por reason y por pareja, con
//! los targets más frecuentes— calculado sobre la misma lista que la
//! respuesta ya publicaba, para que las partes cuadren con el total.
//!
//! Lo que se mide:
//!
//! - el desglose del grafo completo (`overview`) cuadra con la longitud de
//!   su lista de pendientes;
//! - el desglose acotado (`pack`) cuadra con su total aunque la muestra
//!   sea de diez;
//! - el fixture es conocido: una llamada ambigua (`helper` declarado dos
//!   veces) y un trait que no existe (`MissingTrait`) dejan pendientes de
//!   ambos reasons y de ambos kinds, y ambos targets aparecen en
//!   `top_targets`.

use cognicode_core::interface::goals::{GoalEnvironment, overview, pack};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Escribe un fichero, creando su directorio.
fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().expect("a file has a parent")).expect("directory");
    std::fs::write(path, contents).expect("the file is written");
}

/// Un árbol con dos agujeros conocidos: una llamada ambigua (el nombre
/// `helper` lo declaran dos ficheros) y un trait que no existe.
fn partially_tied_tree() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().to_path_buf();
    write(
        &root.join("src/one.rs"),
        "pub fn helper() -> u32 {\n    1\n}\n",
    );
    write(
        &root.join("src/two.rs"),
        "pub fn helper() -> u32 {\n    2\n}\n",
    );
    write(
        &root.join("src/lib.rs"),
        "pub fn caller() -> u32 {\n    helper()\n}\n\npub struct Thing;\n\nimpl MissingTrait for Thing {}\n",
    );
    (dir, root)
}

fn sum(counts: &Value, field: &str) -> u64 {
    counts
        .as_array()
        .expect("counts are a list")
        .iter()
        .map(|entry| entry[field].as_u64().expect("each count is a number"))
        .sum()
}

/// Cada lista del desglose va ordenada por count descendente y, a igualdad,
/// por nombre ascendente.
fn assert_ordered(entries: &Value, name_field: &str) {
    let entries = entries.as_array().expect("entries are a list");
    for pair in entries.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let (count_a, count_b) = (
            a["count"].as_u64().expect("count"),
            b["count"].as_u64().expect("count"),
        );
        assert!(
            count_a > count_b
                || (count_a == count_b
                    && a[name_field].as_str().expect("name")
                        <= b[name_field].as_str().expect("name")),
            "ordered by count desc, then name asc: {a:?} before {b:?}"
        );
    }
}

/// Las tres vistas del desglose cuadran con el total reportado.
fn assert_reconciles(breakdown: &Value, reported_total: u64) {
    assert_eq!(
        breakdown["total"].as_u64().expect("total is a number"),
        reported_total,
        "the breakdown counts the same list the total reports: {breakdown:?}"
    );
    assert_eq!(
        sum(&breakdown["by_kind"], "count"),
        reported_total,
        "per kind: {breakdown:?}"
    );
    assert_eq!(
        sum(&breakdown["by_reason"], "count"),
        reported_total,
        "per reason: {breakdown:?}"
    );
    assert_eq!(
        sum(&breakdown["by_kind_and_reason"], "count"),
        reported_total,
        "per (kind, reason): {breakdown:?}"
    );
    assert_ordered(&breakdown["by_kind"], "kind");
    assert_ordered(&breakdown["by_reason"], "reason");
    assert_ordered(&breakdown["top_targets"], "target");
}

/// `overview` publica la lista entera: su desglose cuadra con su longitud y
/// nombra los dos agujeros del fixture.
#[test]
fn the_full_coverage_breaks_down_what_it_could_not_tie() {
    let (_tmp, root) = partially_tied_tree();

    let answer = overview::overview(&GoalEnvironment::new(&root, None)).expect("the goal answers");
    let answer = serde_json::to_value(answer).expect("the answer is JSON");
    let coverage = &answer["coverage"];

    assert_eq!(coverage["status"], "partial", "{coverage:?}");
    let listed = coverage["pending_references"]
        .as_array()
        .expect("the pending references are a list")
        .len() as u64;
    assert!(
        listed > 0,
        "the fixture leaves references pending: {coverage:?}"
    );

    let breakdown = &coverage["pending_breakdown"];
    assert_reconciles(breakdown, listed);

    let reasons: Vec<&str> = breakdown["by_reason"]
        .as_array()
        .expect("reasons are a list")
        .iter()
        .map(|entry| entry["reason"].as_str().expect("reason"))
        .collect();
    assert!(
        reasons.contains(&"ambiguous"),
        "the ambiguous call: {breakdown:?}"
    );
    assert!(
        reasons.contains(&"unresolved"),
        "the trait nobody declares: {breakdown:?}"
    );

    let kinds: Vec<&str> = breakdown["by_kind"]
        .as_array()
        .expect("kinds are a list")
        .iter()
        .map(|entry| entry["kind"].as_str().expect("kind"))
        .collect();
    assert!(
        kinds.contains(&"calls"),
        "the ambiguous call: {breakdown:?}"
    );
    assert!(
        kinds.contains(&"inherits"),
        "the trait nobody declares: {breakdown:?}"
    );

    let targets: Vec<&str> = breakdown["top_targets"]
        .as_array()
        .expect("targets are a list")
        .iter()
        .map(|entry| entry["target"].as_str().expect("target"))
        .collect();
    assert!(targets.contains(&"helper"), "top targets: {targets:?}");
    assert!(
        targets.contains(&"MissingTrait"),
        "top targets: {targets:?}"
    );
}

/// `pack` publica una muestra de diez: su desglose cuadra con el total
/// exacto, no con la muestra.
#[test]
fn the_bounded_coverage_breaks_down_beyond_the_sample() {
    let (_tmp, root) = partially_tied_tree();

    let answer = pack::run(
        &GoalEnvironment::new(&root, None),
        &json!({ "symbols": ["caller"], "max_tokens": 400 }),
    )
    .expect("the goal answers");
    let coverage = &answer["coverage"];

    let reported = coverage["pending_references_total"]
        .as_u64()
        .expect("the total is a number");
    assert!(
        reported > 0,
        "the fixture leaves references pending: {coverage:?}"
    );
    assert!(
        coverage["pending_references"]
            .as_array()
            .expect("sample")
            .len()
            <= 10,
        "the sample stays bounded: {coverage:?}"
    );

    assert_reconciles(&coverage["pending_breakdown"], reported);
}
