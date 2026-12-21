fn main() {
    slint_build::compile("ui/settings.slint")
        .expect("Failed to compile Skript UI");
}