//! Project one focused, adapter-owned form to exactly the roles requested
//! by a gesture. A code is never included in an ordinary login.
use mellow_host::forms::{Document, Form, Purpose, Role, Target};
use mellow_passwords::{connector, policy};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    Login,
    Selected,
    Code,
    Capture,
    Suggest,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Focused {
    target: Target,
    focused: u64,
}

impl Focused {
    // A replacement watch issues fresh document and revision numbers. The
    // shell has separately verified the original LoginTarget (including its
    // document context). Form and field IDs belong to the live DOM nodes.
    pub fn same_fields(&self, next: &Self) -> bool {
        self.focused == next.focused
            && self.target.id == next.target.id
            && self.target.purpose == next.target.purpose
            && self.target.fields == next.target.fields
            && self.target.document.origin == next.target.document.origin
    }

    pub fn from_report(
        document: Document,
        revision: u64,
        forms: Vec<Form>,
        overflow: bool,
    ) -> Option<Self> {
        if overflow || !document.top_level() || forms.len() > 8 {
            return None;
        }
        let mut focused = forms.into_iter().filter(|form| form.focused.is_some());
        let form = focused.next()?;
        let id = form.focused?;
        if focused.next().is_some() || !form.fields.iter().any(|f| f.id == id) {
            return None;
        }
        let target = Target {
            document,
            revision,
            id: form.id,
            purpose: form.purpose,
            fields: form.fields,
        };
        (target.valid()
            && target.fields.iter().enumerate().all(|(i, f)| {
                f.role == Role::Code || !target.fields[..i].iter().any(|other| other.role == f.role)
            }))
        .then_some(Self {
            target,
            focused: id,
        })
    }

    pub fn project(&self, mode: Mode) -> Option<Target> {
        use Role::*;
        let mut result = self.target.clone();
        let signup = matches!(result.purpose, Purpose::NewAccount | Purpose::Change);
        result.fields.retain(|field| match mode {
            Mode::Login => matches!(field.role, Username | CurrentPassword) && !signup,
            Mode::Selected => {
                field.id == self.focused && matches!(field.role, Username | CurrentPassword)
            }
            Mode::Code => field.role == Code,
            Mode::Capture => {
                field.role == Username
                    || field.role == if signup { NewPassword } else { CurrentPassword }
            }
            Mode::Suggest => signup && matches!(field.role, NewPassword | Confirmation),
        });
        if !result.fields.iter().any(|field| field.id == self.focused)
            || mode == Mode::Suggest && !result.roles().contains(&NewPassword)
            || mode == Mode::Capture && !result.save_source()
        {
            return None;
        }
        Some(result)
    }
}

pub(super) fn generate(target: &Target) -> Option<connector::Secret> {
    let (mut min, mut max) = (None::<u32>, None::<u32>);
    for field in &target.fields {
        if field.patterned || !matches!(field.role, Role::NewPassword | Role::Confirmation) {
            return None;
        }
        min = min.max(field.min);
        if let Some(cap) = field.max {
            max = Some(max.unwrap_or(cap).min(cap));
        }
    }
    policy::generate(min, max)
}

pub(super) fn lookup(role: Role) -> Option<connector::Role> {
    match role {
        Role::Username => Some(connector::Role::Username),
        Role::CurrentPassword => Some(connector::Role::Password),
        Role::Code => Some(connector::Role::Otp),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Role::*;
    use mellow_host::forms::Field;

    fn report(purpose: Purpose, roles: &[Role], focused: u64) -> Focused {
        let origin = "https://shop.test:8443".to_owned();
        let document = Document {
            generation: 1,
            top: 1,
            frame: 1,
            frame_id: 0,
            top_origin: origin.clone(),
            origin,
        };
        let fields = roles
            .iter()
            .enumerate()
            .map(|(i, role)| Field {
                id: i as u64 + 1,
                role: *role,
                min: None,
                max: None,
                patterned: false,
            })
            .collect();
        let form = Form {
            id: 1,
            purpose,
            fields,
            focused: Some(focused),
        };
        Focused::from_report(document, 1, vec![form], false).unwrap()
    }

    #[test]
    fn a_login_never_includes_a_code() {
        let fields = [Username, CurrentPassword, Code, Code];
        let login = report(Purpose::SignIn, &fields, 2);
        assert_eq!(login.project(Mode::Login).unwrap().roles(), &fields[..2]);
        assert_eq!(
            login.project(Mode::Selected).unwrap().roles(),
            [CurrentPassword]
        );
        assert!(login.project(Mode::Code).is_none());
        let code = report(Purpose::SignIn, &fields, 3);
        assert!(code.project(Mode::Login).is_none());
        let target = code.project(Mode::Code).unwrap();
        assert_eq!(target.roles(), [Code]);
        assert_eq!(target.fields.len(), 2);
    }

    #[test]
    fn password_change_never_saves_the_old_password_or_fills_it_with_a_suggestion() {
        let fields = [Username, CurrentPassword, NewPassword, Confirmation];
        let mut change = report(Purpose::Change, &fields, 3);
        assert!(change.project(Mode::Login).is_none());
        assert_eq!(
            change.project(Mode::Capture).unwrap().roles(),
            [Username, NewPassword]
        );
        let target = change.project(Mode::Suggest).unwrap();
        assert_eq!(target.roles(), [NewPassword, Confirmation]);
        assert_eq!(generate(&target).unwrap().expose().len(), 20);
        change.target.fields[3].max = Some(8);
        change.target.fields[2].min = Some(24);
        assert!(generate(&change.project(Mode::Suggest).unwrap()).is_none());
        change.target.fields[3].max = None;
        change.target.fields[3].patterned = true;
        assert!(generate(&change.project(Mode::Suggest).unwrap()).is_none());
    }
}
