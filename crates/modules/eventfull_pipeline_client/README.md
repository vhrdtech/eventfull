# eventfull_pipeline_client

The app's side of a pipeline module that is a program of its own: `PipelineProgram` starts it as
`eventfull_module_client::Program` does, answers the contract's calls, and attaches its feed. `eventfull_pipeline_host`
runs a job on it.
