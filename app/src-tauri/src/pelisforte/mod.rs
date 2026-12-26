//! Scraper de pelisforte.se (WordPress con el tema "torofilm"): solo películas.
//!
//! Igual que en `jkanime`, las funciones `parse_*` son puras (reciben HTML y devuelven
//! datos) para poder probarlas con páginas guardadas, sin red. Las funciones `async`
//! hacen las peticiones.

pub mod search;
