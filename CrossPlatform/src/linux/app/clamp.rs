//! Centres one child and stops it growing past a reading width.
use gtk4::{self as gtk, glib, prelude::*, subclass::prelude::*};

mod imp {
    use super::*;
    use std::cell::Cell;

    #[derive(Default)]
    pub struct Clamp {
        pub width: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Clamp {
        const NAME: &'static str = "KoettClamp";
        type Type = super::Clamp;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Clamp {}

    impl LayoutManagerImpl for Clamp {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(
            &self,
            widget: &gtk::Widget,
            orientation: gtk::Orientation,
            for_size: i32,
        ) -> (i32, i32, i32, i32) {
            let Some(child) = widget.first_child() else {
                return (0, 0, -1, -1);
            };
            let (least, natural) = if orientation == gtk::Orientation::Vertical {
                let width = if for_size < 0 {
                    -1
                } else {
                    self.child_width(&child, for_size)
                };
                let (least, natural, _, _) = child.measure(orientation, width);
                (least, natural)
            } else {
                let (least, natural, _, _) = child.measure(orientation, for_size);
                (least, natural.min(self.width.get()).max(least))
            };
            (least, natural, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, baseline: i32) {
            if let Some(child) = widget.first_child() {
                let inner = self.child_width(&child, width);
                child.size_allocate(
                    &gtk::Allocation::new((width - inner).max(0) / 2, 0, inner, height),
                    baseline,
                );
            }
        }
    }

    impl Clamp {
        fn child_width(&self, child: &gtk::Widget, width: i32) -> i32 {
            let (least, _, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
            width.min(self.width.get()).max(least)
        }
    }
}

glib::wrapper! {
    pub struct Clamp(ObjectSubclass<imp::Clamp>) @extends gtk::LayoutManager;
}

pub fn clamp(child: &impl IsA<gtk::Widget>, width: i32) -> gtk::Box {
    let layout: Clamp = glib::Object::new();
    layout.imp().width.set(width);
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    outer.set_layout_manager(Some(layout));
    outer.append(child);
    outer
}
