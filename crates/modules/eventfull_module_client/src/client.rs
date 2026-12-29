//! The client of a contract.

use eventfull_module_host::ClientError;
use wire_weaver_client::{ClientConfig, PreparedConnection, WwClient};

/// Connects the client `C` over `config`.
///
/// # Errors
///
/// No link.
pub async fn link<C: WwClient>(config: ClientConfig) -> Result<C, ClientError> {
    Ok(PreparedConnection::<C>::new(config).connect().await?)
}

/// Makes the client of a contract and the type of its programs.
///
/// - `contract`: the root trait of the contract, `local` its async trait, as a path in a string, `trait` the same as a path.
/// - `terms`: how a host treats such a module.
/// - `client`: the name of the bare link. Its calls have only the limits of the link's own config.
/// - `program`: the name of the type around a [Program](crate::Program). It starts and ends as that does and gives its calls
///   by `program()`. Implement the contract's trait for it, each call through [Program::call](crate::Program::call).
///
/// The crate that uses it needs `eventfull_module_api`, `eventfull_module_host`, `wire_weaver` and `wire_weaver_client`
/// beside the contract.
#[macro_export]
macro_rules! client {
    (
        contract: $api:ident :: $root:ident,
        terms: $terms:path,
        trait: $trait:path,
        local: $local:literal,
        client: $client:ident,
        program: $program:ident $(,)?
    ) => {
        /// The bare link to a program: its calls have only the limits of the link's own config. An app takes the started
        /// program in its place.
        pub struct $client {
            /// The link.
            pub cmd: $crate::private::Commander,
        }

        impl $crate::private::WwClient for $client {
            fn default_config() -> $crate::private::ClientConfig {
                $crate::private::ClientConfig::default()
            }

            fn try_from_cmd(cmd: $crate::private::Commander) -> ::core::result::Result<Self, $crate::private::Error> {
                Ok(Self { cmd })
            }
        }

        /// The generated calls.
        mod calls {
            ::wire_weaver::ww_codegen!($api :: $root for super::$client, client = "std_client", impl_local_trait = $local,);
        }

        impl ::eventfull_module_host::ModuleClient for $client {
            type Level<'a> = <Self as $trait>::Module<'a>;

            fn level(&self) -> Self::Level<'_> {
                <Self as $trait>::module(self)
            }
        }

        /// A module that runs as a program of its own, and is a module of the contract as one built in is.
        ///
        /// See [Program](eventfull_module_client::Program) for its limits, its runtime and its end.
        #[derive(Debug)]
        pub struct $program($crate::Program<$client>);

        impl $program {
            /// Starts the module `file` if the person allows it in `list`, as [Program::start](eventfull_module_client::Program::start).
            ///
            /// # Errors
            ///
            /// See [StartError](eventfull_module_host::StartError). Nothing is left running.
            ///
            /// # Panics
            ///
            /// Outside a tokio runtime with its I/O and its time on.
            pub fn start(
                list: &::eventfull_module_host::AllowList,
                file: &::eventfull_module_host::ModuleFile,
                starter: &::eventfull_module_host::Starter,
            ) -> impl Future<Output = ::core::result::Result<Self, ::eventfull_module_host::StartError>> + use<> {
                let started = $crate::Program::start(list, file, &$terms, starter);
                async move { started.await.map(Self) }
            }

            /// With another limit for each call than the contract's.
            #[must_use]
            pub fn with_answer_max(self, answer_max: ::core::time::Duration) -> Self {
                Self(self.0.with_answer_max(answer_max))
            }

            /// The program, whatever its contract.
            pub const fn program(&self) -> &$crate::Program<$client> {
                &self.0
            }

            /// What this system leaves open to the program.
            pub fn open(&self) -> &[::eventfull_module_host::OpenPart] {
                self.0.open()
            }

            /// What the program wrote to standard error so far.
            pub fn said(&self) -> String {
                self.0.said()
            }

            /// Ends the program. Jobs it still works on are gone.
            pub async fn end(self) -> ::eventfull_module_host::Ended {
                self.0.end().await
            }
        }
    };
}

/// Gives the `program` of a contract that mounts a block feed the method `attach`. The contract's `trait` is that of
/// [client!](crate::client), used in the same module.
///
/// With `client`, the client gets the same `attach`, for tests that have a link and no started program.
/// The crate that uses it needs `eventfull_feed_api` too.
#[macro_export]
macro_rules! feed_client {
    (trait: $trait:path, client: $client:ident, program: $program:ident $(,)?) => {
        $crate::feed_client!(@level $trait, $client);
        $crate::feed_client!(trait: $trait, program: $program);
    };
    (@level $trait:path, $client:ident) => {
        impl $client {
            /// Attaches the feed as the program's `attach` does, for a client without its program. No call has a limit in time.
            ///
            /// # Errors
            ///
            /// The module refuses, its answer breaks the contract, or the link fails.
            pub async fn attach(
                &self,
                cx: &::wire_weaver::CallContext,
                request: ::eventfull_feed_api::AttachOwned,
            ) -> ::core::result::Result<
                (::eventfull_feed_api::AttachedOwned, ::eventfull_module_host::feed::HostCarrier),
                ::eventfull_module_host::feed::AttachError,
            > {
                $crate::feed_client!(@attach $trait, self, cx, request)
            }
        }
    };
    (@attach $trait:path, $client:expr, $cx:expr, $request:expr) => {{
        let level = <_ as $trait>::feed($client);
        let links = ::eventfull_module_host::feed::Links {
            input: level.input().await.map_err(::wire_weaver::call::Error::from)?,
            output: level.output(),
            output_taken: level.output_taken().await.map_err(::wire_weaver::call::Error::from)?,
            input_taken: level.input_taken(),
        };
        ::eventfull_module_host::feed::attach(&level, $cx, $request, links).await
    }};
    (trait: $trait:path, program: $program:ident $(,)?) => {
        impl $program {
            /// Attaches the feed that the module is ready for: the module's answer, and this end of the link.
            ///
            /// # Errors
            ///
            /// The module refuses, its answer breaks the contract, or the link fails.
            pub async fn attach(
                &self,
                cx: &::wire_weaver::CallContext,
                request: ::eventfull_feed_api::AttachOwned,
            ) -> ::core::result::Result<
                (::eventfull_feed_api::AttachedOwned, ::eventfull_module_host::feed::HostCarrier),
                ::eventfull_module_host::feed::AttachError,
            > {
                let attached = async { $crate::feed_client!(@attach $trait, self.0.client(), cx, request) };
                self.0.call("attach", ::std::boxed::Box::pin(attached)).await
            }
        }
    };
}
