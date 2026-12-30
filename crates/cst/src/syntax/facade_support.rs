//! Shared implementation of the typed nodes in the versioned syntax
//! modules. Each node accepts the syntax kinds listed for its version.

/// Wrap a node for one F# version. Reuse the underlying node's debug
/// format so a caller can compare the same tree across versions.
macro_rules! facade_node {
    ($name:ident: $($kind:ident)|+) => {
        #[doc = concat!(
            "A typed view of the following syntax kinds in this F# version.\n\n",
            $("* `", stringify!($kind), "`\n",)+
        )]
        #[derive(Clone, PartialEq, Eq, Hash)]
        pub struct $name(crate::syntax::union::$name);

        impl ::std::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                ::std::fmt::Debug::fmt(&self.0, f)
            }
        }

        impl crate::syntax::AstNode for $name {
            fn can_cast(kind: crate::syntax::SyntaxKind) -> bool {
                matches!(kind, $(crate::syntax::SyntaxKind::$kind)|+)
            }

            fn cast(node: crate::syntax::SyntaxNode) -> Option<Self> {
                if Self::can_cast(node.kind()) {
                    crate::syntax::union::$name::cast(node).map(Self)
                } else {
                    None
                }
            }

            fn syntax(&self) -> &crate::syntax::SyntaxNode {
                self.0.syntax()
            }
        }

        impl $name {
            #[doc = concat!(
                "Read the same node as [`", stringify!($name),
                "`](crate::syntax::", stringify!($name),
                ") with access to syntax from all language versions."
            )]
            #[cfg(feature = "unstable-union")]
            pub fn to_union(&self) -> crate::syntax::union::$name {
                self.0.clone()
            }
        }
    };
}

pub(crate) use facade_node;
