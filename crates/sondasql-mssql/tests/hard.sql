CREATE SCHEMA [sal]]es]
GO
CREATE TYPE dbo.phone FROM varchar(20) NOT NULL
GO
CREATE TYPE dbo.ids AS TABLE (id int NOT NULL PRIMARY KEY, name nvarchar(10) NULL)
GO
CREATE SEQUENCE dbo.numbers AS int START WITH 10 INCREMENT BY 5 MINVALUE 10 MAXVALUE 1000 CYCLE CACHE 7
GO
CREATE SEQUENCE [sal]]es].[order no] AS bigint START WITH 1
GO
SELECT NEXT VALUE FOR dbo.numbers
GO 3
CREATE FUNCTION dbo.tax (@a money) RETURNS money WITH SCHEMABINDING AS BEGIN RETURN @a * 0.23 END
GO
CREATE FUNCTION dbo.with_tax (@a money) RETURNS money AS BEGIN RETURN @a + dbo.tax(@a) END
GO
CREATE TABLE dbo.zz_parent (
  a int NOT NULL,
  b nvarchar(20) COLLATE Polish_CS_AS NOT NULL,
  tax int NULL,
  CONSTRAINT pk_parent PRIMARY KEY NONCLUSTERED (b DESC, a),
  CONSTRAINT uq_parent UNIQUE CLUSTERED (a) WITH (FILLFACTOR = 80)
)
GO
CREATE TABLE dbo.child (
  id bigint IDENTITY(100, 10) NOT NULL PRIMARY KEY,
  pa int NOT NULL,
  pb nvarchar(20) COLLATE Polish_CS_AS NOT NULL,
  self bigint NULL,
  tel dbo.phone,
  price money NOT NULL CONSTRAINT [df;price] DEFAULT 1.5,
  gross AS dbo.with_tax(price),
  stored AS price * 2 PERSISTED NOT NULL,
  label nvarchar(50) NOT NULL DEFAULT N'it''s; GO',
  made datetime2(3) NOT NULL DEFAULT SYSUTCDATETIME(),
  number int NOT NULL DEFAULT NEXT VALUE FOR dbo.numbers,
  few int SPARSE NULL,
  who uniqueidentifier ROWGUIDCOL NOT NULL DEFAULT NEWSEQUENTIALID(),
  stamp rowversion,
  doc xml NULL,
  place geometry NULL,
  CONSTRAINT fk_parent FOREIGN KEY (pb, pa) REFERENCES dbo.zz_parent (b, a) ON UPDATE CASCADE,
  CONSTRAINT fk_self FOREIGN KEY (self) REFERENCES dbo.child (id),
  CONSTRAINT ck_price CHECK (price >= 0 AND label <> N'GO'),
  CHECK (few > 0)
)
GO
CREATE INDEX ix_inc ON dbo.child (price DESC, number) INCLUDE (label, made) WHERE price > 10 WITH (FILLFACTOR = 70)
GO
CREATE UNIQUE INDEX [ux]]child] ON dbo.child (number, id) WITH (IGNORE_DUP_KEY = ON)
GO
CREATE PRIMARY XML INDEX px ON dbo.child (doc)
GO
CREATE XML INDEX sx ON dbo.child (doc) USING XML INDEX px FOR PATH
GO
CREATE SPATIAL INDEX sp ON dbo.child (place) WITH (BOUNDING_BOX = (0, 0, 100, 100))
GO
CREATE TABLE dbo.heap (a int, b varchar(10)) WITH (DATA_COMPRESSION = ROW)
GO
CREATE INDEX hx ON dbo.heap (a) WITH (DATA_COMPRESSION = PAGE)
GO
CREATE TABLE dbo.[names, all] (a int NULL, b varchar(max) NULL)
GO
CREATE CLUSTERED COLUMNSTORE INDEX cc ON dbo.[names, all]
GO
CREATE TABLE dbo.untrusted (a int, b int, CONSTRAINT ck_off CHECK (a > 0))
GO
INSERT dbo.untrusted VALUES (1, 1)
GO
ALTER TABLE dbo.untrusted NOCHECK CONSTRAINT ck_off
GO
INSERT dbo.untrusted VALUES (-1, 2)
GO
CREATE TABLE dbo.history_of (
  id int NOT NULL PRIMARY KEY, v int,
  s datetime2 GENERATED ALWAYS AS ROW START HIDDEN NOT NULL,
  e datetime2 GENERATED ALWAYS AS ROW END HIDDEN NOT NULL,
  PERIOD FOR SYSTEM_TIME (s, e)
) WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = dbo.history_past))
GO
INSERT dbo.history_of (id, v) VALUES (1, 1)
GO
CREATE TABLE [sal]]es].[order] (
  id int IDENTITY PRIMARY KEY,
  [order no] bigint NOT NULL CONSTRAINT df_no DEFAULT NEXT VALUE FOR [sal]]es].[order no],
  child bigint NULL CONSTRAINT fk_child REFERENCES dbo.child (id) ON DELETE SET NULL
)
GO
INSERT dbo.zz_parent VALUES (1, N'Żółw', 1), (2, N'żółw', NULL)
GO
INSERT dbo.child (pa, pb, tel, price, doc, place, few) VALUES
  (1, N'Żółw', '123', 10.1234, N'<a/>', geometry::Point(1, 2, 0), 5),
  (2, N'żółw', '', 922337203.5, NULL, NULL, NULL)
GO
UPDATE dbo.child SET self = 110 WHERE id = 100
GO
INSERT dbo.heap VALUES (NULL, 'x'), (1, NULL)
GO
INSERT [sal]]es].[order] (child) VALUES (100), (NULL)
GO
DELETE [sal]]es].[order] WHERE id = 2
GO
EXEC sp_addextendedproperty N'MS_Description', N'A table''s text', N'SCHEMA', N'dbo', N'TABLE', N'child'
GO
EXEC sp_addextendedproperty N'MS_Description', N'żółć', N'SCHEMA', N'dbo', N'TABLE', N'child', N'COLUMN', N'price'
GO
CREATE VIEW dbo.z_first WITH SCHEMABINDING AS SELECT id, price, label FROM dbo.child
GO
CREATE UNIQUE CLUSTERED INDEX iv ON dbo.z_first (id)
GO
CREATE INDEX iv2 ON dbo.z_first (label) INCLUDE (price)
GO
-- a comment before it
CREATE VIEW dbo.a_later AS SELECT id, N'
GO
' AS text FROM dbo.z_first /* GO */
GO
CREATE FUNCTION dbo.cheap (@max money) RETURNS TABLE AS RETURN (SELECT id FROM dbo.a_later WHERE id < @max)
GO
CREATE FUNCTION dbo.filled () RETURNS @t TABLE (a int PRIMARY KEY) AS BEGIN INSERT @t VALUES (1); RETURN END
GO
CREATE PROCEDURE dbo.[do it] @list dbo.ids READONLY, @out int OUTPUT AS
BEGIN
  SET NOCOUNT ON;
  SELECT @out = COUNT(*) FROM @list;
END
GO
CREATE PROCEDURE [sal]]es].[do it] AS SELECT * FROM dbo.child
GO
SET QUOTED_IDENTIFIER OFF
GO
CREATE PROCEDURE dbo.old_style AS SELECT "text" AS a
GO
SET QUOTED_IDENTIFIER ON
GO
CREATE TRIGGER dbo.tr_child ON dbo.child AFTER INSERT, UPDATE AS SET NOCOUNT ON
GO
CREATE TRIGGER dbo.tr_off ON dbo.heap INSTEAD OF DELETE AS SET NOCOUNT ON
GO
DISABLE TRIGGER dbo.tr_off ON dbo.heap
GO
GRANT SELECT ON dbo.child TO public
GO
GRANT UPDATE ON dbo.child (price) TO public
GO
GRANT EXECUTE ON SCHEMA::[sal]]es] TO public
