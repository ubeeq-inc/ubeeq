//! Batch protocol for the local synthetic fixtures only.
use serde_json::{Value, json};
use ubeeq_organizations::*;
fn compare(case: &Value) -> Result<Value, Error> {
    let data = &case["input"];
    Ok(match case["op"].as_str().expect("operation") {
        "prepareOrganizationCreation" => prepare_organization_creation(data, &Utc)?,
        "validateWorkspaceOwnership" => validate_workspace_ownership(data)?.clone(),
        "hasWorkspaceCapability" => json!(has_workspace_capability(data)?),
        "requireWorkspaceCapability" => {
            require_workspace_capability(data)?;
            Value::Null
        }
        "validateWorkspaceGrant" => {
            validate_workspace_grant(&data["grant"], &data["ownership"], &data["membership"])?
                .clone()
        }
        "prepareInvitationAcceptance" => prepare_invitation_acceptance(data, &Utc)?,
        "validateMembershipChange" => {
            validate_membership_change(data)?;
            Value::Null
        }
        "validateOwnershipTransferCommit" => {
            validate_ownership_transfer_commit(data)?;
            Value::Null
        }
        _ => panic!("unknown operation"),
    })
}
fn main() {
    let cases: Vec<Value> = serde_json::from_reader(std::io::stdin().lock()).expect("local cases");
    let results = cases
        .iter()
        .map(|c| match compare(c) {
            Ok(v) => json!({"result":v}),
            Err(e) => json!({"code":e.code,"message":e.message}),
        })
        .collect::<Vec<_>>();
    serde_json::to_writer(std::io::stdout().lock(), &results).expect("fixture responses");
}
