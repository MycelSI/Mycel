# services

Les services backend de Mycel. Un dossier par service.

Un service écrit en Rust s'ajoute comme crate au workspace : ajoute son chemin
dans `members` du `Cargo.toml` racine, par exemple `"services/*"`.
