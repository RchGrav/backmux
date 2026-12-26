//! Dynamic Blacklist permission model: Declaration + Configuration + Restrictions.
//! Every capability is an independently addressable boolean; presets only seed restrictions.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Capability {
    BackgroundAnimation,
    ForegroundAdjustment,
    VisualGlyphSubstitution,
    VisualTextDisplacement,
    VisualTextDisintegration,
    TerminalContentMutation,
    PassthroughTransparency,
    ContrastMitigation,
    HighlightOffset,
}

impl Capability {
    pub const ALL: [Self; 9] = [
        Self::BackgroundAnimation,
        Self::ForegroundAdjustment,
        Self::VisualGlyphSubstitution,
        Self::VisualTextDisplacement,
        Self::VisualTextDisintegration,
        Self::TerminalContentMutation,
        Self::PassthroughTransparency,
        Self::ContrastMitigation,
        Self::HighlightOffset,
    ];

    pub fn warning_text(self) -> &'static str {
        match self {
            Self::VisualGlyphSubstitution => {
                "Replaces displayed characters visually while keeping underlying terminal text intact."
            }
            Self::VisualTextDisplacement => {
                "Visually shifts terminal lines or characters off-grid (application text and clicks remain at their original positions)."
            }
            Self::VisualTextDisintegration => {
                "Visually turns displayed characters into particles; underlying terminal text and recordings remain unchanged."
            }
            Self::TerminalContentMutation => {
                "Modifies the terminal's actual screen buffer. Agents, copy/paste, and recordings will see the altered text."
            }
            _ => "Non-disruptive compositor rendering behavior.",
        }
    }
}

/// Static declaration of what an effect is capable of doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EffectDeclaration {
    pub can_background_animation: bool,
    pub can_foreground_adjustment: bool,
    pub can_visual_glyph_substitution: bool,
    pub can_visual_text_displacement: bool,
    pub can_visual_text_disintegration: bool,
    pub can_terminal_content_mutation: bool,
    pub can_passthrough_transparency: bool,
    pub can_contrast_mitigation: bool,
    pub can_highlight_offset: bool,
}

impl EffectDeclaration {
    pub fn background_only() -> Self {
        Self {
            can_background_animation: true,
            can_foreground_adjustment: true,
            can_passthrough_transparency: true,
            can_contrast_mitigation: true,
            can_highlight_offset: true,
            ..Default::default()
        }
    }

    /// Combine declarations across active effects without inflating permissions
    /// from inactive effects.
    pub fn union<I: IntoIterator<Item = Self>>(iter: I) -> Self {
        let mut out = Self::default();
        for d in iter {
            out.can_background_animation |= d.can_background_animation;
            out.can_foreground_adjustment |= d.can_foreground_adjustment;
            out.can_visual_glyph_substitution |= d.can_visual_glyph_substitution;
            out.can_visual_text_displacement |= d.can_visual_text_displacement;
            out.can_visual_text_disintegration |= d.can_visual_text_disintegration;
            out.can_terminal_content_mutation |= d.can_terminal_content_mutation;
            out.can_passthrough_transparency |= d.can_passthrough_transparency;
            out.can_contrast_mitigation |= d.can_contrast_mitigation;
            out.can_highlight_offset |= d.can_highlight_offset;
        }
        out
    }

    pub fn capable(self, cap: Capability) -> bool {
        match cap {
            Capability::BackgroundAnimation => self.can_background_animation,
            Capability::ForegroundAdjustment => self.can_foreground_adjustment,
            Capability::VisualGlyphSubstitution => self.can_visual_glyph_substitution,
            Capability::VisualTextDisplacement => self.can_visual_text_displacement,
            Capability::VisualTextDisintegration => self.can_visual_text_disintegration,
            Capability::TerminalContentMutation => self.can_terminal_content_mutation,
            Capability::PassthroughTransparency => self.can_passthrough_transparency,
            Capability::ContrastMitigation => self.can_contrast_mitigation,
            Capability::HighlightOffset => self.can_highlight_offset,
        }
    }
}

/// Explicit per-effect instruction booleans (never replaced by an enum alone).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectConfig {
    pub allow_background_animation: bool,
    pub allow_foreground_adjustment: bool,
    pub allow_visual_glyph_substitution: bool,
    pub allow_visual_text_displacement: bool,
    pub allow_visual_text_disintegration: bool,
    pub allow_terminal_content_mutation: bool,
    pub use_passthrough_transparency: bool,
    pub apply_contrast_mitigation: bool,
    pub apply_highlight_offset: bool,
    pub recommend_color_margins: bool,
    pub reject_on_denied_capability: bool,
}

impl Default for EffectConfig {
    fn default() -> Self {
        Self {
            allow_background_animation: true,
            allow_foreground_adjustment: true,
            allow_visual_glyph_substitution: false,
            allow_visual_text_displacement: false,
            allow_visual_text_disintegration: false,
            allow_terminal_content_mutation: false,
            use_passthrough_transparency: true,
            apply_contrast_mitigation: true,
            apply_highlight_offset: true,
            recommend_color_margins: true,
            reject_on_denied_capability: false,
        }
    }
}

impl EffectConfig {
    pub fn enabled(self, cap: Capability) -> bool {
        match cap {
            Capability::BackgroundAnimation => self.allow_background_animation,
            Capability::ForegroundAdjustment => self.allow_foreground_adjustment,
            Capability::VisualGlyphSubstitution => self.allow_visual_glyph_substitution,
            Capability::VisualTextDisplacement => self.allow_visual_text_displacement,
            Capability::VisualTextDisintegration => self.allow_visual_text_disintegration,
            Capability::TerminalContentMutation => self.allow_terminal_content_mutation,
            Capability::PassthroughTransparency => self.use_passthrough_transparency,
            Capability::ContrastMitigation => self.apply_contrast_mitigation,
            Capability::HighlightOffset => self.apply_highlight_offset,
        }
    }
}

/// User-facing presets that configure `UserRestrictions` booleans.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisruptionPreset {
    #[default]
    BackgroundOnly,
    VisualEffects,
    Unrestricted,
}

/// Dynamic blacklist: explicit booleans the user has prohibited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserRestrictions {
    pub prohibit_background_animation: bool,
    pub prohibit_foreground_adjustment: bool,
    pub prohibit_visual_glyph_substitution: bool,
    pub prohibit_visual_text_displacement: bool,
    pub prohibit_visual_text_disintegration: bool,
    pub prohibit_terminal_content_mutation: bool,
}

impl Default for UserRestrictions {
    fn default() -> Self {
        Self::from_preset(DisruptionPreset::BackgroundOnly)
    }
}

impl UserRestrictions {
    pub fn from_preset(preset: DisruptionPreset) -> Self {
        match preset {
            DisruptionPreset::BackgroundOnly => Self {
                prohibit_background_animation: false,
                prohibit_foreground_adjustment: false,
                prohibit_visual_glyph_substitution: true,
                prohibit_visual_text_displacement: true,
                prohibit_visual_text_disintegration: true,
                prohibit_terminal_content_mutation: true,
            },
            DisruptionPreset::VisualEffects => Self {
                prohibit_background_animation: false,
                prohibit_foreground_adjustment: false,
                prohibit_visual_glyph_substitution: false,
                prohibit_visual_text_displacement: false,
                prohibit_visual_text_disintegration: false,
                prohibit_terminal_content_mutation: true,
            },
            DisruptionPreset::Unrestricted => Self {
                prohibit_background_animation: false,
                prohibit_foreground_adjustment: false,
                prohibit_visual_glyph_substitution: false,
                prohibit_visual_text_displacement: false,
                prohibit_visual_text_disintegration: false,
                prohibit_terminal_content_mutation: false,
            },
        }
    }

    pub fn prohibits(self, cap: Capability) -> bool {
        match cap {
            Capability::BackgroundAnimation => self.prohibit_background_animation,
            Capability::ForegroundAdjustment => self.prohibit_foreground_adjustment,
            Capability::VisualGlyphSubstitution => self.prohibit_visual_glyph_substitution,
            Capability::VisualTextDisplacement => self.prohibit_visual_text_displacement,
            Capability::VisualTextDisintegration => self.prohibit_visual_text_disintegration,
            Capability::TerminalContentMutation => self.prohibit_terminal_content_mutation,
            Capability::PassthroughTransparency
            | Capability::ContrastMitigation
            | Capability::HighlightOffset => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapabilityOutcome {
    Allowed,
    DisabledByConfig,
    DeniedByPolicy,
    NotDeclared,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapabilityCheck {
    pub capability: Capability,
    pub outcome: CapabilityOutcome,
}

/// Observable result of evaluating `Declaration`, `Configuration`, and `Restrictions`.
#[derive(Clone, Debug)]
pub struct CapabilityReport {
    pub checks: Vec<CapabilityCheck>,
    pub effect_rejected: bool,
    pub warnings: Vec<&'static str>,
}

impl CapabilityReport {
    pub fn evaluate(
        decl: EffectDeclaration,
        cfg: EffectConfig,
        restrictions: UserRestrictions,
    ) -> Self {
        let mut checks = Vec::with_capacity(Capability::ALL.len());
        let mut warnings = Vec::new();
        let mut any_denied = false;
        for cap in Capability::ALL {
            let outcome = if !decl.capable(cap) {
                CapabilityOutcome::NotDeclared
            } else if !cfg.enabled(cap) {
                CapabilityOutcome::DisabledByConfig
            } else if restrictions.prohibits(cap) {
                any_denied = true;
                warnings.push(cap.warning_text());
                CapabilityOutcome::DeniedByPolicy
            } else {
                CapabilityOutcome::Allowed
            };
            checks.push(CapabilityCheck { capability: cap, outcome });
        }
        Self {
            checks,
            effect_rejected: cfg.reject_on_denied_capability && any_denied,
            warnings,
        }
    }

    pub fn is_allowed(&self, cap: Capability) -> bool {
        !self.effect_rejected
            && self
                .checks
                .iter()
                .any(|c| c.capability == cap && c.outcome == CapabilityOutcome::Allowed)
    }

    pub fn outcome_of(&self, cap: Capability) -> CapabilityOutcome {
        self.checks
            .iter()
            .find(|c| c.capability == cap)
            .map_or(CapabilityOutcome::NotDeclared, |c| c.outcome)
    }
}
