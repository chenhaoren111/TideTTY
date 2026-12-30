//! Animated tab borders are composited independently of the terminal.
//! GPUI draws the tinted title and border, so the busy state is readable
//! even when motion is disabled or the window has no native layer.
use crate::design::TabGlow;

#[derive(Default)]
pub(super) struct TabLights(Vec<Light>);

struct Light {
    spec: TabGlow,
    #[cfg(target_os = "macos")]
    native: Option<mac::Trail>,
}

impl TabLights {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn contains(&self, id: u64) -> bool {
        self.0.iter().any(|light| light.spec.id == id)
    }

    pub(super) fn sync(&mut self, visible: &[TabGlow], window: &gpui::Window) {
        if visible.is_empty() {
            self.clear();
            return;
        }
        self.0
            .retain(|light| visible.iter().any(|s| s.id == light.spec.id));
        #[cfg(target_os = "macos")]
        let host = mac::Host::get(window);
        for &spec in visible {
            let light = match self.0.iter_mut().find(|l| l.spec.id == spec.id) {
                Some(l) => l,
                None => {
                    self.0.push(Light {
                        spec,
                        #[cfg(target_os = "macos")]
                        native: None,
                    });
                    self.0.last_mut().unwrap()
                }
            };
            #[cfg(target_os = "macos")]
            if let Some(host) = &host {
                host.update(light, spec);
            } else {
                light.native = None;
            }
            light.spec = spec;
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{Light, TabGlow};
    use crate::design::TAB_RADIUS;
    use objc2::rc::Retained;
    use objc2_app_kit::NSView;
    use objc2_core_graphics::{CGColor, CGPath};
    use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, ns_string};
    use objc2_quartz_core::{
        CACurrentMediaTime, CAKeyframeAnimation, CALayer, CAMediaTiming, CAReplicatorLayer,
        CATransaction, kCAAnimationPaced, kCAAnimationRotateAuto,
    };

    const PERIOD: f64 = 1.85;
    const SEGMENTS: isize = 16;
    const INSET: f64 = 0.75;
    pub(super) struct Host {
        view: Retained<NSView>,
        layer: Retained<CALayer>,
        scale: f64,
    }
    pub(super) struct Trail {
        layer: Retained<CAReplicatorLayer>,
        frame: NSRect,
        scale: f64,
    }

    impl Drop for Trail {
        fn drop(&mut self) {
            self.layer.removeFromSuperlayer();
        }
    }

    impl Host {
        pub(super) fn get(window: &gpui::Window) -> Option<Self> {
            let view = crate::native_view(window, MainThreadMarker::new()?)?;
            let layer = view.layer()?;
            Some(Self {
                view,
                layer,
                scale: f64::from(window.scale_factor()),
            })
        }
        fn frame(&self, spec: TabGlow) -> NSRect {
            // GPUI uses points from the top left. Let AppKit handle any
            // additional transform between the view and its backing layer.
            let r = spec.bounds;
            let view = self.view.bounds();
            let y = if self.view.isFlipped() {
                f64::from(r.y)
            } else {
                view.size.height - f64::from(r.y + r.h)
            };
            self.view.convertRectToLayer(NSRect::new(
                NSPoint::new(view.origin.x + f64::from(r.x), view.origin.y + y),
                NSSize::new(f64::from(r.w), f64::from(r.h)),
            ))
        }
        pub(super) fn update(&self, light: &mut Light, spec: TabGlow) {
            let frame = self.frame(spec);
            let movable = light.native.as_ref().is_some_and(|t| {
                t.scale == self.scale
                    && t.frame.size == frame.size
                    && light.spec.accent == spec.accent
                    && t.layer
                        .superlayer()
                        .is_some_and(|parent| std::ptr::eq(&*parent, &*self.layer))
            });
            if movable && light.native.as_ref().is_some_and(|t| t.frame == frame) {
                return;
            }
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            if let Some(trail) = light.native.as_mut().filter(|_| movable) {
                trail.layer.setFrame(frame);
                trail.frame = frame;
            } else {
                light.native = Some(self.make_trail(frame, spec.accent));
            }
            CATransaction::commit();
        }
        fn make_trail(&self, frame: NSRect, accent: u32) -> Trail {
            // Only one moving capsule. The compositor repeats it at small
            // time offsets to form a soft 32 pt trail at any tab width.
            let radius = f64::from(TAB_RADIUS) - INSET;
            let size = NSSize::new(
                frame.size.width - 2. * INSET,
                frame.size.height - 2. * INSET,
            );
            let path_rect = NSRect::new(NSPoint::new(INSET, INSET), size);
            let perimeter =
                2. * (size.width + size.height - 4. * radius) + std::f64::consts::TAU * radius;
            let layer = CAReplicatorLayer::layer();
            layer.setFrame(frame);
            layer.setContentsScale(self.scale);
            layer.setInstanceCount(SEGMENTS);
            layer.setInstanceDelay(PERIOD * 2. / perimeter);
            layer.setInstanceAlphaOffset(-1. / SEGMENTS as f32);
            let dot = CALayer::layer();
            dot.setBounds(NSRect::new(
                NSPoint::new(0., 0.),
                NSSize::new(3., 2. * INSET),
            ));
            dot.setCornerRadius(INSET);
            dot.setContentsScale(self.scale);
            let c = |shift: u32| f64::from((accent >> shift) & 255) / 255.;
            let color = CGColor::new_srgb(c(16), c(8), c(0), 1.);
            dot.setBackgroundColor(Some(&color));
            layer.addSublayer(&dot);
            self.layer.addSublayer(&layer);
            let animation = CAKeyframeAnimation::animationWithKeyPath(Some(ns_string!("position")));
            // SAFETY: a null transform denotes identity. The two constants
            // are immutable values supplied by the system QuartzCore framework.
            unsafe {
                let path = CGPath::with_rounded_rect(path_rect, radius, radius, std::ptr::null());
                animation.setPath(Some(&path));
                animation.setCalculationMode(kCAAnimationPaced);
                animation.setRotationMode(Some(kCAAnimationRotateAuto));
            }
            animation.setDuration(PERIOD);
            animation.setRepeatCount(f32::MAX);
            // Keep all tabs in phase through switches and width changes.
            let now = dot.convertTime_fromLayer(CACurrentMediaTime(), None);
            animation.setBeginTime(now - now.rem_euclid(PERIOD) - PERIOD);
            dot.addAnimation_forKey(&animation, Some(ns_string!("tab-highlight")));
            Trail {
                layer,
                frame,
                scale: self.scale,
            }
        }
    }
}
