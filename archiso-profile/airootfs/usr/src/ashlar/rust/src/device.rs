//! Which device this is. AshlarOS is one system for all of them, with the same updates; what is fitted to a single one
//! asks here. The shell scripts read the same file (`ashlar-session`, `ashlar-autostart`).

use std::fs;

const PRODUCT: &str = "/sys/class/dmi/id/product_name";
const SURFACE: &str = "Surface Go 2";

pub struct Device {
    product: String,
}

impl Device {
    pub fn this() -> Self {
        Self::named(&fs::read_to_string(PRODUCT).unwrap_or_default())
    }

    fn named(product: &str) -> Self {
        Self { product: product.trim().into() }
    }

    /// The tuned speakers, the infrared camera and the Type Cover are only here.
    pub fn is_surface(&self) -> bool {
        self.product == SURFACE
    }

    pub fn is_elitebook(&self) -> bool {
        self.product.contains("EliteBook")
    }

    /// For a sentence such as "AshlarOS on …"
    pub fn name(&self) -> &str {
        if self.is_surface() || self.is_elitebook() { &self.product } else { "this computer" }
    }

    /// "tablet" or "computer"
    pub fn kind(&self) -> &'static str {
        if self.is_surface() { "tablet" } else { "computer" }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_are_told_apart() {
        let (surface, elitebook, other) =
            (Device::named("Surface Go 2\n"), Device::named("HP EliteBook x360 1030 G2\n"), Device::named("Standard PC (Q35 + ICH9, 2009)"));
        assert!(surface.is_surface() && !surface.is_elitebook());
        assert!(elitebook.is_elitebook() && !elitebook.is_surface());
        assert_eq!([surface.name(), elitebook.name(), other.name()], ["Surface Go 2", "HP EliteBook x360 1030 G2", "this computer"]);
        assert_eq!([surface.kind(), elitebook.kind()], ["tablet", "computer"]);
    }
}
