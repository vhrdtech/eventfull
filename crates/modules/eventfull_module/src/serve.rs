//! The server of a contract, made from its local trait.

/// Makes the server of a contract from the contract's local trait, as a private module `served` with a `run` that
/// [runs](crate::run) the program, and `parts` for [serve_over](crate::serve_over).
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
/// All six are needed, in this order:
///
/// - `contract`: the contract's crate, two colons, and the trait with `#[ww_api_root]` in it. The crate is written as one name.
/// - `terms`: the constant of the contract's crate that is its `Contract`: how large a message may be, how long a call
///   may take, how much a credit sink buffers.
/// - `local`: the path of the contract's local trait as text in quotes. `module` implements this trait.
/// - `id`, `wire`: the two constants the contract's crate has for its API root, `<ROOT>_FULL_GID` and
///   `<ROOT>_WIRE_VERSION`. A host compares them with its own.
/// - `module`: the author's type, by a path that starts with `crate::`. All calls share one value of it, so it is
///   `Send`, `Sync` and holds no borrow; what a call changes stands behind a lock.
///
/// A sink of the contract is a method of the local trait that reads its items to their end. It runs beside the calls, on
/// their thread: work between two items that takes long holds them up. The items of an open credit sink also come while a
/// call runs, but opening any sink or stream waits for the calls before it: a host opens them before a long call.
///
/// The module's crate depends on the contract's crate, `eventfull_module_api` and `wire_weaver`, which the generated
/// code names, and on `ww_stream` where the contract has a credit sink.
///
/// # The end
///
/// Only the open input keeps the program alive. When the app closes it, a call that waits is dropped at its `.await`,
/// and a call that computes or blocks is cut off about 150 ms later, wherever it is. So a call that writes a file writes
/// it beside and renames it when it is whole. [run](crate::run) says more, also about panics and long work.
///
/// # Errors of the compiler
///
/// - `the trait bound Levels: Trialled is not satisfied`, once for each item of the contract: `module` does not implement
///   the trait of `local`.
/// - `Levels cannot be shared between threads safely`: a field of `module` is not `Sync`, such as a `Cell`.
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

            use $crate::private::{Backend, COMPACT_VERSION, Connection, LinkConfig, MakeBackend, Pumps, Serves, ServesSinks, SinkLimits};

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

            impl ServesSinks for Server {
                type Handle = Arc<$module>;

                fn service_handle(&self) -> Arc<$module> {
                    Arc::clone(&self.module)
                }

                fn sink_limits(&self) -> SinkLimits {
                    SinkLimits::new(SinkLimits::DEFAULT.items_queued_max, $terms.credit.get())
                }
            }

            impl Backend for Server {}

            /// All calls share the module, on a thread of its own.
            const fn shared_by_all_calls<T: Send + Sync + 'static>() {}
            const _: () = shared_by_all_calls::<$module>();

            #[expect(clippy::unused_async_trait_impl, reason = "generated: a call without an answer waits for nothing")]
            mod api_impl {
                ::wire_weaver::ww_codegen!($api :: $root for super::Server, server = true, serve_trait = $local,);
            }

            /// Runs the program: serves `module`, or does what an argument asks with `shape`.
            pub fn run(module: $module, shape: &::eventfull_module_api::ShapeOwned) -> ExitCode {
                let (link, make) = parts(module);
                $crate::run(shape, &$terms, link, make)
            }

            /// The link of the contract, and what makes the server of a connection from `module`.
            pub fn parts(module: $module) -> (LinkConfig<'static>, impl MakeBackend + Send + 'static) {
                let module = Arc::new(module);
                let link = LinkConfig::new($id, $wire, api_impl::api_hash(), api_impl::image_facts(), COMPACT_VERSION);
                let make = move |connection: &Connection| Server {
                    module: Arc::clone(&module),
                    pumps: connection.pumps.clone(),
                };
                (link, make)
            }
        }
    };
    ($($other:tt)*) => {
        ::core::compile_error!(
            "serve! takes contract, terms, local, id, wire and module, all six in this order: see the docs of eventfull_module::serve!"
        );
    };
}
