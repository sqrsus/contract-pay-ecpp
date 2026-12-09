use crate::error::{Result, StoreError};
use crate::schema;
use ctp_core::contract::{BidMethod, Contract, ContractStatus, ContractType, PricingMethod};
use ctp_core::date::now_iso;
use ctp_core::ledger::{
    CategoryRow, ContractSummary, LedgerRow, PeriodRow, SummaryDim, SummaryFilter, SummaryRow,
};
use ctp_core::money::Money;
use ctp_core::payment::{PayMethod, Payment, PaymentStatus};
use ctp_core::project::{Contact, Contractor, Project};
use ctp_core::rate::Rate;
use rusqlite::{Connection, OptionalExtension, Row};

fn conv<T>(v: Option<T>, field: &str) -> rusqlite::Result<T> {
    v.ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            Box::new(StoreError::Inconsistent(format!("字段 {field} 取值非法"))),
        )
    })
}

fn money(v: i64) -> Money {
    Money::from_cent(v)
}

// 仓储按业务聚合拆分；外部仍以 `repo::xxx` 访问，全部经 pub use 重导出。
mod archive;
mod attachment;
mod contract;
mod history;
mod payment;
mod report;

pub use archive::*;
pub use attachment::*;
pub use contract::*;
pub use history::*;
pub use payment::*;
pub use report::*;
