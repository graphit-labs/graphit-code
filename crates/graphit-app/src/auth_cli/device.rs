//! CLI Device authorization shares the Native profile publication producer.
use super::{
    LoginArguments,
    broker::{Error, validate},
};
use graphit_auth::{
    broker::oauth::{NativeOAuth, device::DeviceInstructions},
    profile_manager::{BrokerLoginSelection, NativeProfileManager},
    store::AuthPublicationEffect,
};
use std::io;

pub async fn login<'a>(
    input: &'a LoginArguments,
    manager: &'a NativeProfileManager<'a>,
    oauth: &'a NativeOAuth<'a>,
    announce: impl FnOnce(&DeviceInstructions) -> io::Result<()>,
    now: impl FnOnce() -> io::Result<i64>,
) -> Result<AuthPublicationEffect, Error> {
    validate(input)?;
    let mut pending = manager
        .begin_device_broker_login(
            oauth,
            BrokerLoginSelection {
                profile: &input.profile,
                provider: &input.provider,
                s3_disabled: input.s3_disabled,
            },
        )
        .await
        .map_err(Error::Login)?;
    announce(pending.instructions().map_err(Error::Login)?).map_err(Error::Announce)?;
    let received = pending.receive().await.map_err(Error::Login)?;
    received
        .publish(now().map_err(Error::Clock)?)
        .await
        .map_err(Error::Login)
}
