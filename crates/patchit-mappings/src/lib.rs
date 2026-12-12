//! Java obfuscation mappings: parsing, merging and remapping.
//!
//! A [`Mappings`] is a table of names in several *namespaces* — for
//! example `official` (the obfuscated names a game ships with),
//! `intermediary` and `named` (readable names). Every class, field and
//! method has one name per namespace; member descriptors are stored in the
//! first namespace and converted on demand.
//!
//! Supported formats ([`Format`]):
//!
//! | Format | Typical source | Namespaces after parsing |
//! |---|---|---|
//! | Tiny v2 | Fabric: Yarn, Intermediary, Loom output | as in the header |
//! | Tiny v1 | older Fabric mappings | as in the header |
//! | ProGuard | Mojang's official mappings (`client.txt`) | `named`, `official` |
//! | SRG | Forge/MCP `joined.srg` | `official`, `srg` |
//! | TSRG v1 | MCPConfig `joined.tsrg` | `official`, `srg` |
//! | TSRG v2 | MCPConfig (`tsrg2 obf srg id`) | as in the header |
//!
//! Namespaces can be renamed ([`Mappings::rename_namespace`]), mappings
//! that share a namespace can be [merged](Mappings::merge) (e.g. Mojang's
//! `named → official` with Intermediary's `official → intermediary` gives
//! `named → intermediary`), and a [`Remapper`] translates class names,
//! descriptors, generic signatures and member references between two
//! namespaces.
//!
//! ```
//! use patchit_mappings::Mappings;
//!
//! let tiny = "tiny\t2\t0\tofficial\tnamed\n\
//!             c\ta\tcom/example/Game\n\
//!             \tf\tI\tb\thp\n\
//!             \tm\t(La;)V\tc\tcopyFrom\n";
//! let m = Mappings::parse(tiny)?;
//! let r = m.remapper("named", "official")?;
//! assert_eq!(r.class("com/example/Game"), "a");
//! assert_eq!(r.desc("(Lcom/example/Game;)V"), "(La;)V");
//! assert_eq!(r.method("com/example/Game", "copyFrom", "(Lcom/example/Game;)V"), "c");
//! assert_eq!(r.member_ref("Lcom/example/Game;hp:I"), "La;b:I");
//! # Ok::<(), patchit_mappings::Error>(())
//! ```

mod desc;
mod error;
pub mod format;
mod model;
mod remap;

pub use desc::{for_each_class_in_desc, java_type_to_desc, map_desc, map_signature};
pub use error::{Error, Result};
pub use format::Format;
pub use model::{ClassMapping, Mappings, MemberMapping};
pub use remap::Remapper;
