//! Finds or creates the caller's account.

use serde::{Deserialize, Serialize};
use subs_domain::access_token::Caller;
use subs_domain::account::{display_name, Email, Role};
use worker::{D1Database, D1Type, Env, Result};

use crate::store::{audit, bind, new_id, now};

/// Whether someone may use Subs yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// Signed in, but needs the club code or someone's approval.
    Waiting,
    Approved,
    /// Refused everything, so the contract's `Account` never says this.
    Blocked,
}

/// The contract's `Account`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub display_name: String,
    pub roles: Vec<Role>,
    pub access: Access,
    /// For Stripe's receipt. Not part of the contract.
    #[serde(skip)]
    pub email: String,
}

impl Account {
    pub fn is_admin(&self) -> bool {
        self.roles.contains(&Role::Admin)
    }

    /// Coaches, treasurers and admins see who has paid, and mark cash.
    pub fn sees_payments(&self) -> bool {
        !self.roles.is_empty()
    }
}

#[derive(Deserialize)]
struct Row {
    id: String,
    display_name: String,
    email: String,
    roles: Option<String>,
    approved_at: Option<String>,
    blocked_at: Option<String>,
}

/// The caller's account, created on first use. Returns `None` if there is no account yet and
/// the token has no verified email address to create one with.
pub async fn resolve(caller: &Caller, db: &D1Database, env: &Env) -> Result<Option<Account>> {
    let mut account = match find(db, &caller.subject).await? {
        Some(account) => account,
        None => {
            let Some(email) = &caller.verified_email else {
                return Ok(None);
            };
            create(db, caller, email).await?;
            let Some(account) = find(db, &caller.subject).await? else {
                return Ok(None);
            };
            account
        }
    };

    // Neither a role nor being a first admin gets round a block.
    if account.access == Access::Blocked {
        return Ok(Some(account));
    }
    if !account.is_admin() && is_first_admin(caller, env) {
        make_admin(db, &account.id).await?;
        account.roles.push(Role::Admin);
    }
    // Whoever gave them a role has vouched for them.
    if !account.roles.is_empty() {
        account.access = Access::Approved;
    }
    Ok(Some(account))
}

async fn find(db: &D1Database, subject: &str) -> Result<Option<Account>> {
    let row: Option<Row> = bind(
        db,
        "SELECT account.id, account.display_name, account.email,
                account.approved_at, account.blocked_at,
                (SELECT group_concat(role) FROM account_role WHERE account_id = account.id) AS roles
         FROM login JOIN account ON account.id = login.account_id
         WHERE login.auth_subject = ?1",
        &[D1Type::Text(subject)],
    )?
    .first(None)
    .await?;
    Ok(row.map(|row| Account {
        id: row.id,
        display_name: row.display_name,
        email: row.email,
        access: match (row.blocked_at, row.approved_at) {
            (Some(_), _) => Access::Blocked,
            (None, Some(_)) => Access::Approved,
            (None, None) => Access::Waiting,
        },
        roles: Role::parse_list(row.roles.as_deref()),
    }))
}

/// Adds the login. It joins the account that already has this verified email address, or a
/// new one. Safe if two requests do this at once.
async fn create(db: &D1Database, caller: &Caller, email: &Email) -> Result<()> {
    let created_at = now()?;
    let subject = D1Type::Text(&caller.subject);
    let account = bind(
        db,
        "INSERT INTO account (id, auth_subject, email, display_name, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
        &[
            D1Type::Text(&new_id()?),
            D1Type::Text(&caller.subject),
            D1Type::Text(email.as_str()),
            D1Type::Text(&display_name(caller.name.as_deref(), email)),
            D1Type::Text(&created_at),
        ],
    )?;
    let login = bind(
        db,
        "INSERT INTO login (auth_subject, account_id, created_at)
         SELECT ?1, id, ?3 FROM account WHERE email = ?2 ON CONFLICT DO NOTHING",
        &[
            subject,
            D1Type::Text(email.as_str()),
            D1Type::Text(&created_at),
        ],
    )?;
    db.batch(vec![account, login]).await?;
    Ok(())
}

/// Whether the caller is one of the people named in the private `BOOTSTRAP_ADMIN_EMAILS`
/// setting. Uses the address verified for this sign-in, not the one stored.
fn is_first_admin(caller: &Caller, env: &Env) -> bool {
    let (Some(email), Ok(setting)) = (&caller.verified_email, env.secret("BOOTSTRAP_ADMIN_EMAILS"))
    else {
        return false;
    };
    email.is_listed_in(&setting.to_string())
}

async fn make_admin(db: &D1Database, account_id: &str) -> Result<()> {
    let role = bind(
        db,
        "INSERT INTO account_role (account_id, role, granted_by, granted_at)
         VALUES (?1, 'admin', NULL, ?2) ON CONFLICT DO NOTHING",
        &[D1Type::Text(account_id), D1Type::Text(&now()?)],
    )?;
    let entry = audit(db, account_id, "role.bootstrap_admin", account_id, None)?;
    db.batch(vec![role, entry]).await?;
    Ok(())
}
