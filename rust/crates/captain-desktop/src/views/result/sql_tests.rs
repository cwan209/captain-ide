use super::*;

fn one(sql: &str) -> Table {
    let mut all = tables([sql]);
    assert_eq!(all.len(), 1, "{all:?}");
    all.remove(0)
}

fn names(all: &[Table]) -> Vec<&str> {
    all.iter().map(|t| t.name.as_str()).collect()
}

#[test]
fn a_table_as_drizzle_writes_it_for_sqlite() {
    let t = one("CREATE TABLE `lessons` (
        `id` integer PRIMARY KEY AUTOINCREMENT NOT NULL,
        `student_id` integer NOT NULL, -- who, and (when)
        `at` integer DEFAULT (CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)) NOT NULL,
        `note` text DEFAULT 'a, b; it''s' NOT NULL,
        `attendance` text,
        FOREIGN KEY (`student_id`) REFERENCES `students`(`id`) ON UPDATE no action,
        CONSTRAINT \"kind\" CHECK(\"lessons\".\"kind\" IN ('regular', 'trial'))
    );
    --> statement-breakpoint
    CREATE INDEX `lessons_at` ON `lessons` (`at`);");
    let columns: Vec<_> = t.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(columns, ["id", "student_id", "at", "note", "attendance"]);
    assert!(t.columns[0].primary);
    assert_eq!(t.columns[1].to.as_deref(), Some("students"));
    assert_eq!(t.columns[3].kind, "text");
    let required: Vec<_> = t.columns.iter().map(|c| c.required).collect();
    assert_eq!(required, [true, true, true, true, false]);
}

#[test]
fn postgres_with_its_schema_and_keys_added_later() {
    let all = tables(["CREATE TABLE IF NOT EXISTS public.\"users\" (
            id uuid DEFAULT gen_random_uuid(), email varchar(255) UNIQUE,
            CONSTRAINT users_pk PRIMARY KEY (id));
        CREATE FUNCTION f() RETURNS trigger AS $body$ BEGIN CREATE TABLE no (id int); END $body$;
        CREATE TEMP TABLE aside (id int);
        create table orders (id serial primary key, buyer uuid references public.users(id),
            total numeric(10, 2) not null, seller uuid);
        ALTER TABLE ONLY orders ADD CONSTRAINT o FOREIGN KEY (seller) REFERENCES public.users (id);
        ALTER TABLE orders ADD COLUMN note text, ADD paid boolean NOT NULL;"]);
    assert_eq!(names(&all), ["users", "orders"]);
    assert!(all[0].columns[0].primary && all[0].columns[1].unique);
    let to: Vec<_> = all[1].columns.iter().map(|c| c.to.as_deref()).collect();
    assert_eq!(to, [None, Some("users"), None, Some("users"), None, None]);
    assert_eq!(all[1].columns[5].name, "paid");
}

#[test]
fn the_tables_are_those_left_at_the_end() {
    let all = tables([
        "CREATE TABLE a (id int); CREATE TABLE b (id int, a_id int REFERENCES a(id));",
        "CREATE TABLE __new_a (id int, name text); DROP TABLE a;
         ALTER TABLE __new_a RENAME TO a; DROP TABLE IF EXISTS gone;",
        "-- +goose Up\nCREATE TABLE c (id int);\n-- +goose Down\nDROP TABLE c;",
    ]);
    assert_eq!(names(&all), ["b", "a", "c"]);
    assert_eq!(all[1].columns.len(), 2);
}

#[test]
fn mysql_s_own_lines_are_no_columns() {
    let t = one(
        "CREATE TABLE `t` (`id` int NOT NULL, `key` text, PRIMARY KEY (`id`),
        KEY `k` (`key`), UNIQUE KEY `u` (`id`, `key`)) ENGINE=InnoDB;",
    );
    assert_eq!(t.columns.len(), 2);
    assert!(!t.columns[0].unique);
}

#[test]
fn half_a_file_or_no_sql_is_no_tables() {
    for sql in [
        "",
        "CREATE TABLE",
        "CREATE TABLE x (id int",
        "'",
        "/* a",
        "$$",
        "SELECT 1; 表",
    ] {
        assert_eq!(tables([sql]), [], "{sql}");
    }
}
