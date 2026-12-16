//! workspaces dock applet module.

use tinshell_draw::TextStyleWeight;

use crate::applet::{Applet, AppletIcon};

pub struct WorkspacesApplet;

impl WorkspacesApplet {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WorkspacesApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for WorkspacesApplet {
    fn key(&self) -> &'static str {
        "workspaces"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        if let Some(glyph) = icon.glyph {
            let _ = icon.canvas.draw_glyph(
                icon.center.0,
                icon.center.1,
                glyph,
                &icon.style.font_family,
                icon.size,
                icon.colour,
                TextStyleWeight::Normal,
                None,
            );
        }
    }
}
