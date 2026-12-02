use plait_domain_svg::SvgKernel;
use std::sync::Arc;

fn main() {
    plait_runtime::server::run_server(Arc::new(SvgKernel));
}
