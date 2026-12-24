//! The server of a contract, made from its local trait.

/// Makes the server of a contract from the contract's local trait, as a private module `served` with a `run` that
/// [runs](crate::run) the program.
///
/// ```ignore
/// eventfull_module::serve! {
///     contract: trial_api :: Trial,
///     terms: trial_api::CONTRACT,
///     local: "trial_api::Trialled",
///     id: trial_api::TRIAL_FULL_GID,
///     wire: trial_api::TRIAL_WIRE_VERSION,
///     module: crate::Levels,
/// }
///
/// fn main() -> std::process::ExitCode {
///     served::run(Levels::new(), &shape())
/// }
/// ```
///
/// - `contract`: the crate of the contract and its API root.
/// - `terms`: the contract's `Contract`, whose limits the module keeps to.
/// - `local`: the contract's local trait, which `module` implements.
/// - `id`, `wire`: the constants the contract's API root has.
/// - `module`: the author's type. All connections share one value of it.
///
/// The module's crate depends on the contract's crate and on `wire_weaver`, which the generated code names.
#[macro_export]
macro_rules! serve {
    (
        contract: $api:ident :: $root:ident,
        terms: $terms:path,
        local: $local:literal,
        id: $id:path,
        wire: $wire:path,
        module: $module:path $(,)?
    ) => {
        /// The server of the contract, made by `eventfull_module::serve!`.
        mod served {
            use ::std::process::ExitCode;
            use ::std::sync::Arc;

            use $crate::private::{Backend, COMPACT_VERSION, Connection, LinkConfig, Pumps, Serves};

            /// The server of one connection: the shared module and the connection's pumps.
            pub struct Server {
                module: Arc<$module>,
                pumps: Pumps,
            }

            impl Serves for Server {
                type Service = $module;
                type Pumps = Pumps;

                fn service(&self) -> &$module {
                    &self.module
                }

                fn pumps(&self) -> &Pumps {
                    &self.pumps
                }
            }

            impl Backend for Server {}

            mod api_impl {
                ::wire_weaver::ww_codegen!($api :: $root for super::Server, server = true, serve_trait = $local,);
            }

            /// Runs the program: serves `module`, or does what an argument asks with `shape`.
            pub fn run(module: $module, shape: &::eventfull_module_api::ShapeOwned) -> ExitCode {
                let module = Arc::new(module);
                let link = LinkConfig::new($id, $wire, api_impl::api_hash(), api_impl::image_facts(), COMPACT_VERSION);
                $crate::run(shape, &$terms, link, move |connection: &Connection| Server {
                    module: Arc::clone(&module),
                    pumps: connection.pumps.clone(),
                })
            }
        }
    };
}
