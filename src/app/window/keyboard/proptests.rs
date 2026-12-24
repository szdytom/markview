use super::*;
use proptest::prelude::*;

proptest! {
	#[test]
	fn navigation_stops_at_the_first_owner_or_boundary(accept in any::<[bool; 4]>()) {
		for scope in [
			Scope::Viewer, Scope::QuickOpen, Scope::Confirmation,
			Scope::Panel, Scope::Workspace,
		] {
			let mut offered = Vec::new();
			let reply = scope.navigate(|target| {
				offered.push(target);
				accept[target as usize]
			});
			for (i, &target) in offered.iter().enumerate() {
				prop_assert!(!offered[..i].contains(&target));
				prop_assert!(target != Target::Reader || scope == Scope::Workspace);
				prop_assert!(target != Target::Dropdown || scope == Scope::Panel);
				prop_assert!(scope != Scope::Confirmation || target == Target::Controls);
				if accept[target as usize] {
					prop_assert_eq!(i + 1, offered.len());
				}
			}
			let consumed = offered.iter().any(|&t| accept[t as usize]);
			prop_assert_eq!(reply == Reply::Handled, consumed);
			prop_assert_eq!(reply == Reply::Ignored, !consumed && scope == Scope::Workspace);
			if matches!(scope, Scope::Viewer | Scope::QuickOpen) {
				prop_assert!(offered.is_empty());
			}
		}
	}
}
