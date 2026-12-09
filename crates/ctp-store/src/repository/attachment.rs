//! 由 repo.rs 机械拆分而来（重构阶段四）。外部路径 `repo::xxx` 不变。
use super::*;

const ATTACHMENT_COLS: &str = "id, contract_id, att_type, file_name, mime_type, size_bytes, \
    sha256, remark, created_at, created_by, updated_at, updated_by, version";

fn map_attachment(row: &Row) -> rusqlite::Result<ctp_core::attachment::Attachment> {
    Ok(ctp_core::attachment::Attachment {
        id: row.get(0)?,
        contract_id: row.get(1)?,
        kind_code: row.get(2)?,
        file_name: row.get(3)?,
        mime_type: row.get(4)?,
        size_bytes: row.get(5)?,
        sha256: row.get(6)?,
        remark: row.get(7)?,
        created_at: row.get(8)?,
        created_by: row.get(9)?,
        updated_at: row.get(10)?,
        updated_by: row.get(11)?,
        version: row.get(12)?,
    })
}

/// 某合同的附件元数据（不含字节），按类别顺序返回。
pub fn list_attachments(
    conn: &Connection,
    contract_id: &str,
) -> Result<Vec<ctp_core::attachment::Attachment>> {
    let sql = format!(
        "SELECT {ATTACHMENT_COLS} FROM ct_contract_attachment WHERE contract_id = ?1 \
         ORDER BY CASE att_type WHEN 'BID_NOTICE' THEN 1 WHEN 'CONTRACT' THEN 2 \
         WHEN 'PROGRESS_SETTLEMENT' THEN 3 ELSE 4 END"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([contract_id], map_attachment)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 写入或替换某类附件。`(contract_id, att_type)` 唯一，冲突即覆盖。
pub fn upsert_attachment(
    conn: &Connection,
    a: &ctp_core::attachment::Attachment,
    content: &[u8],
) -> Result<()> {
    let size = content.len() as i64;
    if size <= 0 {
        return Err(StoreError::Inconsistent("附件内容为空".into()));
    }
    if size > ctp_core::attachment::MAX_ATTACHMENT_BYTES {
        return Err(StoreError::Inconsistent(format!(
            "附件超过 {} MB 上限",
            ctp_core::attachment::MAX_ATTACHMENT_BYTES / 1024 / 1024
        )));
    }
    conn.execute(
        "INSERT INTO ct_contract_attachment \
            (id, contract_id, att_type, file_name, mime_type, size_bytes, sha256, content, \
             remark, created_at, created_by, updated_at, updated_by, version) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?10,?11,1) \
         ON CONFLICT(contract_id, att_type) DO UPDATE SET \
            file_name = excluded.file_name, mime_type = excluded.mime_type, \
            size_bytes = excluded.size_bytes, sha256 = excluded.sha256, \
            content = excluded.content, remark = excluded.remark, \
            updated_at = excluded.updated_at, updated_by = excluded.updated_by, \
            version = ct_contract_attachment.version + 1",
        rusqlite::params![
            a.id,
            a.contract_id,
            a.kind_code,
            a.file_name,
            a.mime_type,
            size,
            a.sha256,
            content,
            a.remark,
            a.updated_at,
            a.updated_by
        ],
    )?;
    Ok(())
}

/// 取附件字节（打开 / 另存时用）。调用方需自行控制内存，单文件上限 50 MB。
pub fn attachment_bytes(conn: &Connection, id: &str) -> Result<Vec<u8>> {
    let bytes: Option<Vec<u8>> = conn
        .query_row(
            "SELECT content FROM ct_contract_attachment WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    bytes.ok_or_else(|| StoreError::Inconsistent(format!("附件 {id} 不存在")))
}

/// 删除一条附件；返回是否真的删掉了。
/// 删除附件；返回被删记录的 `(att_type, file_name)`，供审计日志记下对象名称。
///
/// 删完就查不到名字了，所以必须先取再删；没命中返回 `None`（调用方据此不写日志）。
pub fn delete_attachment(conn: &Connection, id: &str) -> Result<Option<(String, String)>> {
    let meta: Option<(String, String)> = conn
        .query_row(
            "SELECT att_type, file_name FROM ct_contract_attachment WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some(meta) = meta else {
        return Ok(None);
    };
    let n = conn.execute("DELETE FROM ct_contract_attachment WHERE id = ?1", [id])?;
    Ok(if n > 0 { Some(meta) } else { None })
}

/// 该合同是否已上传某一类附件。
pub fn has_attachment(conn: &Connection, contract_id: &str, kind_code: &str) -> Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM ct_contract_attachment WHERE contract_id = ?1 AND att_type = ?2",
        rusqlite::params![contract_id, kind_code],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

/// 附件数量（详情卡的「附件 n/4」用）。
pub fn attachment_count(conn: &Connection, contract_id: &str) -> Result<i64> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM ct_contract_attachment WHERE contract_id = ?1",
        [contract_id],
        |r| r.get(0),
    )?;
    Ok(n)
}

// ---------------------------------------------------------------- 变更历史
