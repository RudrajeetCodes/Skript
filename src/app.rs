
slint::include_modules!();

pub fn run() -> Result<(), slint::PlatformError> {
    let ui = Overlay::new()?;

    ui.run()
}
