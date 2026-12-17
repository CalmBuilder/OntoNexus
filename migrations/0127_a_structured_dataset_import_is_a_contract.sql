-- 结构化数据集导入：一次 Import Run 是一份带契约的导入计划，不是文档上传。
-- 绑定来源新增 import：契约明确给出的关系/属性/类别词绑定由导入写入，模型对齐器不重问、不覆盖。

ALTER TABLE phrase_bindings
    DROP CONSTRAINT phrase_bindings_decided_by_check,
    ADD CONSTRAINT phrase_bindings_decided_by_check
        CHECK (decided_by IN ('agent', 'person', 'ontology', 'import'));

ALTER TABLE type_bindings
    DROP CONSTRAINT type_bindings_decided_by_check,
    ADD CONSTRAINT type_bindings_decided_by_check
        CHECK (decided_by IN ('agent', 'person', 'import'));

CREATE TABLE dataset_imports (
    id             UUID PRIMARY KEY,
    kb_id          UUID NOT NULL REFERENCES knowledge_bases(id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    mode           TEXT NOT NULL DEFAULT 'mapped' CHECK (mode IN ('bundle', 'mapped')),
    status         TEXT NOT NULL DEFAULT 'draft'
                   CHECK (status IN ('draft', 'validated', 'queued', 'running', 'completed', 'failed', 'canceled')),
    stage          TEXT CHECK (stage IS NULL OR stage IN
                   ('plan_check', 'ontology', 'type_bindings', 'statements',
                    'materialize', 'rules', 'reasoning', 'done')),
    source_id      UUID REFERENCES sources(id) ON DELETE SET NULL,
    mapping_sha    TEXT NOT NULL,
    validated_sha  TEXT,
    options        JSONB NOT NULL DEFAULT '{}'::jsonb,
    summary        JSONB NOT NULL DEFAULT '{}'::jsonb,
    validation     JSONB NOT NULL DEFAULT '{}'::jsonb,
    error          TEXT,
    job_id         BIGINT,
    imported_by    UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    validated_at   TIMESTAMPTZ,
    started_at     TIMESTAMPTZ,
    finished_at    TIMESTAMPTZ,
    UNIQUE (id, kb_id)
);

CREATE INDEX dataset_imports_kb_idx ON dataset_imports (kb_id, created_at DESC, id DESC);
CREATE UNIQUE INDEX dataset_imports_source_idx ON dataset_imports (source_id)
    WHERE source_id IS NOT NULL;

CREATE TABLE dataset_import_files (
    id         UUID PRIMARY KEY,
    import_id  UUID NOT NULL REFERENCES dataset_imports(id) ON DELETE CASCADE,
    position   INTEGER NOT NULL CHECK (position >= 0),
    filename   TEXT NOT NULL,
    format     TEXT NOT NULL CHECK (format IN ('json', 'jsonl', 'csv', 'tsv', 'xlsx', 'xls', 'ods')),
    byte_size  BIGINT NOT NULL CHECK (byte_size >= 0),
    sha256     TEXT NOT NULL,
    status     TEXT NOT NULL DEFAULT 'stored' CHECK (status IN ('stored', 'discovered', 'duplicate', 'failed')),
    error      TEXT,
    UNIQUE (import_id, position),
    UNIQUE (import_id, id)
);

CREATE INDEX dataset_import_files_import_idx ON dataset_import_files (import_id);

CREATE TABLE dataset_import_resources (
    id           UUID PRIMARY KEY,
    import_id    UUID NOT NULL REFERENCES dataset_imports(id) ON DELETE CASCADE,
    file_id      UUID NOT NULL,
    position     INTEGER NOT NULL CHECK (position >= 0),
    resource_key TEXT NOT NULL,
    source_path  TEXT,
    sheet_name   TEXT,
    sheet_index  INTEGER CHECK (sheet_index IS NULL OR sheet_index >= 0),
    sheet_state  TEXT CHECK (sheet_state IS NULL OR sheet_state IN ('visible', 'hidden', 'very_hidden')),
    role         TEXT CHECK (role IS NULL OR role IN
                 ('ontology.classes', 'ontology.relations', 'ontology.attributes',
                  'entities', 'relation_facts', 'attribute_facts', 'business_rules')),
    ignored      BOOLEAN NOT NULL DEFAULT FALSE,
    header_rows  INTEGER NOT NULL DEFAULT 1 CHECK (header_rows = 1),
    dialect      JSONB NOT NULL DEFAULT '{}'::jsonb,
    schema       JSONB NOT NULL DEFAULT '{}'::jsonb,
    mapping      JSONB NOT NULL DEFAULT '{}'::jsonb,
    row_count    BIGINT CHECK (row_count IS NULL OR row_count >= 0),
    header_guess JSONB NOT NULL DEFAULT '{}'::jsonb,
    status       TEXT NOT NULL DEFAULT 'discovered'
                 CHECK (status IN ('discovered', 'previewed', 'running', 'done', 'failed', 'skipped')),
    checkpoint   JSONB NOT NULL DEFAULT '{}'::jsonb,
    stats        JSONB NOT NULL DEFAULT '{}'::jsonb,
    error        TEXT,
    UNIQUE (import_id, id),
    UNIQUE (file_id, resource_key),
    UNIQUE (file_id, position),
    FOREIGN KEY (import_id, file_id)
        REFERENCES dataset_import_files (import_id, id) ON DELETE CASCADE
);

CREATE INDEX dataset_import_resources_import_idx ON dataset_import_resources (import_id);
CREATE INDEX dataset_import_resources_file_idx ON dataset_import_resources (file_id);

CREATE TABLE dataset_import_issues (
    id          UUID PRIMARY KEY,
    import_id   UUID NOT NULL REFERENCES dataset_imports(id) ON DELETE CASCADE,
    file_id     UUID,
    resource_id UUID,
    sheet_name  TEXT,
    row_number  BIGINT CHECK (row_number IS NULL OR row_number >= 1),
    column_name TEXT,
    severity    TEXT NOT NULL CHECK (severity IN ('error', 'warning', 'info')),
    code        TEXT NOT NULL,
    message     TEXT NOT NULL,
    raw         JSONB,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (import_id, file_id)
        REFERENCES dataset_import_files (import_id, id) ON DELETE CASCADE,
    FOREIGN KEY (import_id, resource_id)
        REFERENCES dataset_import_resources (import_id, id) ON DELETE CASCADE
);

CREATE INDEX dataset_import_issues_import_idx ON dataset_import_issues (import_id, severity, code);
CREATE INDEX dataset_import_issues_filter_idx ON dataset_import_issues (import_id, file_id, resource_id, row_number, id);

CREATE TABLE dataset_import_templates (
    id         UUID PRIMARY KEY,
    kb_id      UUID NOT NULL REFERENCES knowledge_bases(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    mapping    JSONB NOT NULL,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (kb_id, name)
);

CREATE INDEX dataset_import_templates_kb_idx ON dataset_import_templates (kb_id, updated_at DESC, id DESC);

CREATE TABLE dataset_import_record_map (
    id              UUID PRIMARY KEY,
    kb_id           UUID NOT NULL REFERENCES knowledge_bases(id) ON DELETE CASCADE,
    import_id       UUID NOT NULL,
    resource_id     UUID NOT NULL,
    row_number      BIGINT NOT NULL CHECK (row_number >= 1),
    record_key      TEXT NOT NULL,
    record_type     TEXT NOT NULL CHECK (record_type IN
                    ('entity_type', 'relation_type', 'attribute_type', 'entity',
                     'relation_fact', 'attribute_fact', 'rule')),
    content_sha256  TEXT NOT NULL,
    target_id       UUID NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (import_id, resource_id, row_number, record_type, record_key),
    FOREIGN KEY (import_id, kb_id)
        REFERENCES dataset_imports (id, kb_id) ON DELETE CASCADE,
    FOREIGN KEY (import_id, resource_id)
        REFERENCES dataset_import_resources (import_id, id) ON DELETE CASCADE
);

CREATE UNIQUE INDEX dataset_import_record_map_data_key_idx
    ON dataset_import_record_map (kb_id, record_type, record_key)
    WHERE record_type IN ('entity', 'relation_fact', 'attribute_fact');
CREATE INDEX dataset_import_record_map_lookup_idx
    ON dataset_import_record_map (kb_id, record_type, record_key, content_sha256);
CREATE INDEX dataset_import_record_map_import_idx ON dataset_import_record_map (import_id, resource_id, row_number);
CREATE INDEX dataset_import_record_map_target_idx ON dataset_import_record_map (target_id);

CREATE UNIQUE INDEX sources_structured_import_idx
    ON sources (kb_id, (config->>'structured_import_id'))
    WHERE kind = 'statements' AND config ? 'structured_import_id';

CREATE FUNCTION public.dataset_import_source_stays_inside_its_kb() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF NEW.source_id IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM public.sources s
         WHERE s.id = NEW.source_id AND s.kb_id = NEW.kb_id
    ) THEN
        RAISE EXCEPTION 'structured import source must belong to the same knowledge base';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER dataset_imports_source_same_kb
    BEFORE INSERT OR UPDATE OF source_id, kb_id ON public.dataset_imports
    FOR EACH ROW EXECUTE FUNCTION public.dataset_import_source_stays_inside_its_kb();

CREATE TRIGGER dataset_imports_keep_their_kb
    BEFORE UPDATE OF kb_id ON public.dataset_imports
    FOR EACH ROW EXECUTE FUNCTION public.kb_ownership_is_not_reassigned();
CREATE TRIGGER dataset_import_templates_keep_their_kb
    BEFORE UPDATE OF kb_id ON public.dataset_import_templates
    FOR EACH ROW EXECUTE FUNCTION public.kb_ownership_is_not_reassigned();
CREATE TRIGGER dataset_import_record_map_keep_their_kb
    BEFORE UPDATE OF kb_id ON public.dataset_import_record_map
    FOR EACH ROW EXECUTE FUNCTION public.kb_ownership_is_not_reassigned();

-- 结构化导入不调对话模型：按 0116/0123 的「不调模型先认领」规则列入 priority 0，
-- 不排在模型抽取积压后面（函数 IMMUTABLE 改了必须重建索引）。
CREATE OR REPLACE FUNCTION job_priority(kind text) RETURNS smallint
LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT CASE WHEN kind IN ('sync_source', 'process_document', 'hydrate_rss_entry',
                              'embed_ontology', 'memory_ingest', 'build_vector_index',
                              'materialize_inferences', 'materialize_typed', 'noop',
                              'dataset_import_run')
                THEN 0::smallint ELSE 1::smallint END
$$;
REINDEX INDEX jobs_priority_claim_idx;
