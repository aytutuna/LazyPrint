//! IPP for Lazy Print: the message codec, the requests a printer is sent and what it answers.
//! Copyright (c) 2026 Alazy Inc. All rights reserved.

pub mod address;
pub mod capabilities;
pub mod client;
pub mod codec;
pub mod endpoint;
pub mod formats;
pub mod http;
pub mod job;
pub mod problems;
pub mod requests;
pub mod retry;
pub mod status;
pub mod trust;
pub mod txt;

pub use codec::{Attribute, BadMessage, Group, Message, Operation, Value, Version, tag};
