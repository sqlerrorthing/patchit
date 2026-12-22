//! Patches and injections: the declarative description of what to change
//! (Mixin's mixin class and its annotated handler methods).

use std::collections::HashMap;
use std::sync::Arc;

use crate::handler::HandlerId;
use crate::injector::Injector;
use crate::local::LocalSelector;
use crate::member::MemberRef;
use crate::point::At;
use crate::unique::UniqueField;

/// Default priority of a patch, as in Mixin.
pub const DEFAULT_PRIORITY: i32 = 1000;

/// A set of injections applied to one or more classes together — the
/// equivalent of one mixin class.
///
/// Patches are applied in ascending [`priority`](Self::priority) (then in
/// registration order). Within a patch, injections are applied in
/// ascending [`Injection::order`].
///
/// As in Mixin, a patch applied later sees the code of earlier ones: its
/// `HEAD` is the first instruction *injected* by an earlier patch, so its
/// code ends up before it. Injections of the same patch at the same
/// instruction run in their order.
#[derive(Debug, Clone)]
pub struct Patch {
    /// For diagnostics, e.g. `mymod::HudMixin`.
    pub name: String,
    /// Internal names of the target classes.
    pub targets: Vec<String>,
    pub priority: i32,
    pub injections: Vec<Injection>,
    /// Fields added to the targets (Mixin's `@Unique` fields), see
    /// [`crate::unique`].
    pub fields: Vec<UniqueField>,
    /// Fields of the targets whose `final` is dropped (Mixin's
    /// `@Mutable`), by runtime name. See [`Patch::mutable`].
    pub mutable: Vec<String>,
    /// The type handlers take the target instance as; see
    /// [`Patch::this_type`].
    pub this_type: Option<String>,
    /// Descriptors of native handlers; see [`Patch::native`].
    pub natives: HashMap<HandlerId, String>,
}

impl Patch {
    pub fn new(name: impl Into<String>) -> Self {
        Patch {
            name: name.into(),
            targets: Vec::new(),
            priority: DEFAULT_PRIORITY,
            injections: Vec::new(),
            fields: Vec::new(),
            mutable: Vec::new(),
            this_type: None,
            natives: HashMap::new(),
        }
    }

    /// Adds a target class (`com/x/Foo` or `com.x.Foo`).
    pub fn target(mut self, class: &str) -> Self {
        self.targets.push(class.replace('.', "/"));
        self
    }

    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    pub fn inject(mut self, injection: Injection) -> Self {
        self.injections.push(injection);
        self
    }

    /// Drops `final` from the field `name` of the targets (Mixin's
    /// `@Mutable`), so writing it (through JNI, or bytecode outside the
    /// constructor) is well defined and the JIT does not fold it as a
    /// constant.
    ///
    /// Only when the class may change members (defined, or a jar):
    /// retransformation cannot change modifiers, and the field stays
    /// `final` (see [`TransformOutput::still_final`](crate::TransformOutput)).
    /// JNI can still write it then, but compiled code may keep using the
    /// old value of a `static final` field. Compile-time constants
    /// (`static final int X = 5`, `final String S = ".."`) are copied into
    /// the code that reads them by `javac` and cannot be changed this way.
    pub fn mutable(mut self, name: &str) -> Self {
        self.mutable.push(name.to_owned());
        self
    }

    /// Handlers take the target instance as this class (internal name)
    /// instead of the target itself: a common super type of several targets,
    /// or `java/lang/Object`. It must be a super type of every target.
    pub fn this_type(mut self, class: &str) -> Self {
        self.this_type = Some(class.replace('.', "/"));
        self
    }

    /// Declares the descriptor of the Rust function behind a native handler,
    /// so that a handler that does not fit its target is an error of this
    /// patch when the class is transformed.
    pub fn native(mut self, handler: HandlerId, desc: impl Into<String>) -> Self {
        self.natives.insert(handler, desc.into());
        self
    }

    /// Adds a field to the targets, see [`crate::unique`].
    pub fn unique(mut self, field: UniqueField) -> Self {
        self.fields.push(field);
        self
    }
}

/// One injector applied at some points of some methods — the equivalent
/// of one `@Inject`/`@Redirect`/... handler.
///
/// The number of points found over all target methods is checked against
/// `require` (error if fewer), `expect` (warning if fewer) and `allow`
/// (error if more).
#[derive(Debug, Clone)]
pub struct Injection {
    /// For diagnostics, e.g. the handler's name.
    pub name: String,
    /// Which methods of the target class to patch; a method is patched if
    /// any selector matches.
    pub methods: Vec<MemberRef>,
    /// Where; the points of all `At`s are merged.
    pub at: Vec<At>,
    pub injector: Arc<dyn Injector>,
    /// Minimum number of points; default 1.
    pub require: Option<usize>,
    pub expect: Option<usize>,
    pub allow: Option<usize>,
    /// Order within the patch; default 1000.
    pub order: i32,
    /// See [`Injection::local`].
    pub locals: Vec<LocalSelector>,
}

impl Injection {
    pub fn new(name: impl Into<String>, injector: impl Injector + 'static) -> Self {
        Injection::from_arc(name, Arc::new(injector))
    }

    pub fn from_arc(name: impl Into<String>, injector: Arc<dyn Injector>) -> Self {
        Injection {
            name: name.into(),
            methods: Vec::new(),
            at: Vec::new(),
            injector,
            require: Some(1),
            expect: None,
            allow: None,
            order: DEFAULT_PRIORITY,
            locals: Vec::new(),
        }
    }

    pub fn method(mut self, selector: MemberRef) -> Self {
        self.methods.push(selector);
        self
    }

    pub fn at(mut self, at: At) -> Self {
        self.at.push(at);
        self
    }

    /// Passes the value a local variable of the target method has at the
    /// point to the handler, as an extra last parameter (MixinExtras'
    /// `@Local`). Works with every injector; several locals are passed in
    /// the order they were added. A [`LocalSelector::mutable`] one can be
    /// changed by the handler. It is an error if the variable cannot be
    /// found at some point.
    pub fn local(mut self, selector: LocalSelector) -> Self {
        self.locals.push(selector);
        self
    }

    pub fn require(mut self, n: usize) -> Self {
        self.require = Some(n);
        self
    }

    pub fn expect(mut self, n: usize) -> Self {
        self.expect = Some(n);
        self
    }

    pub fn allow(mut self, n: usize) -> Self {
        self.allow = Some(n);
        self
    }

    pub fn order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }
}
