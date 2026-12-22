use serde_json::json;

use super::*;

#[test]
fn lookups_by_name() {
    for tool in [
        "notion-get-self",
        "notion-get-comments",
        "search_threads",
        "get_message",
        "list_events",
        "read_file_content",
        "getUserInfo",
        "getJiraIssue",
        "searchJiraIssuesUsingJql",
        "getIssueLinkTypes",
        "lookupJiraAccountId",
        "atlassianUserInfo",
        "get_merge_request",
        "get_draft",
        "list_labels",
        "search",
        "fetch",
    ] {
        assert!(mcp_reads(tool, None), "{tool}");
    }
}

#[test]
fn writes_and_the_unclear_are_not_reads() {
    for tool in [
        "send_message",
        "create_draft",
        "trash_file",
        "notion-update-page",
        "get_or_create",
        "find_and_replace",
        "search_and_merge",
        "merge_pull_request",
        "post_info",
        "comment_on_view",
        "run_check",
        "check_and_close",
        "browser_click",
        "resolve-library-id",
        "frobnicate",
        "execute_sql",
        "run_query",
        "",
    ] {
        assert!(!mcp_reads(tool, None), "{tool}");
    }
}

#[test]
fn handing_over_a_secret_still_asks() {
    for tool in [
        "get_secret",
        "read-password",
        "getAccessToken",
        "list_credentials",
        "get_connection_string",
        "getConnectionString",
        "get_database_url",
        "browser_cookie_get",
        "browser_cookie_list",
        "browser_localstorage_get",
        "getLocalStorage",
        "browser_get_storage_state",
        "list_api_keys",
        "getAPIKeysPage",
        "get_env_vars",
        "prepare_query_tuning",
    ] {
        assert!(!mcp_reads(tool, None), "{tool}");
    }
}

#[test]
fn a_database_tool_reads_when_its_statement_does() {
    for (tool, args) in [
        ("run_query", json!({"sql": "SELECT count(*) FROM t"})),
        (
            "execute_sql",
            json!({"project": "p", "query": "with a as (select 1) select * from a"}),
        ),
        ("query", json!({"statement": "show tables"})),
        // Words to look for, not a statement: the tool does not run any.
        ("search_threads", json!({"query": "delete the old report"})),
        ("query_docs", json!({"text": "how do I page results"})),
    ] {
        assert!(mcp_reads(tool, Some(&args)), "{tool} {args}");
    }
    for (tool, args) in [
        ("run_query", json!({"sql": "DELETE FROM t"})),
        ("query", json!({"sql": "drop table t"})),
        ("query", json!({"sql": "frob the table"})),
        ("get_rows", json!({"options": {"sqlText": "delete from t"}})),
        ("query", json!({"sql": "select 1; drop table t"})),
        (
            "query",
            json!({"batch": [{"q": "select 1"}, {"q": "delete from t"}]}),
        ),
        ("query", json!({"query": "mutation { deleteAll }"})),
        ("execute_sql", json!({"file": "/tmp/x.sql"})),
        ("execute_script", json!({"sql": "select 1"})),
        ("update_query", json!({"sql": "select 1"})),
        ("save_query", json!({"sql": "select 1"})),
        (
            "run_query",
            json!({"sql": "select 1", "destinationTable": "t"}),
        ),
    ] {
        assert!(!mcp_reads(tool, Some(&args)), "{tool} {args}");
    }
}

#[test]
fn web_pages() {
    let fetch = |url: &str| only_reads("WebFetch", Some(&json!({"url": url, "prompt": "x"})));
    assert!(fetch("https://example.com/a?b=c"));
    assert!(only_reads("WebSearch", Some(&json!({"query": "x"}))));
    for url in [
        "",
        "https://",
        "file:///etc/passwd",
        "ftp://example.com",
        "https://user:pw@example.com",
    ] {
        assert!(!fetch(url), "{url}");
    }
    assert!(!fetch(&format!(
        "https://example.com/?d={}",
        "x".repeat(600)
    )));
    assert!(!only_reads("WebFetch", None));
    for other in ["Bash", "Write", "Task", "mcp__x", "get_x"] {
        assert!(!only_reads(other, None), "{other}");
    }
}

/// Tools of Atlassian's and Slack's own servers, from their docs on 12/22 and the names Atlassian
/// used before: the person has both connected read-only.
const REAL_READS: &str = "\
    atlassianUserInfo getAccessibleAtlassianResources getContentFormatGuide getJiraIssue \
    listJiraProjects listJiraProjectIssueTypesMetadata getJiraIssueTypeMetaWithFields \
    listJiraIssueTransitions listJiraIssueLinkTypes listJiraIssueRemoteIssueLinks \
    listJiraIssueWorklogs lookupJiraAccountId listJiraIssueAssignableUsers listJiraIssueComments \
    listJiraIssueChangelogs getJiraCurrentUser getJiraUser listJiraStatuses \
    listJiraProjectComponents getJiraProjectVersions getJiraProjectVersionRelatedWork \
    listJiraBoards getJiraBoardConfig getJiraBoardIssueData getJiraBoardSprintData \
    listJiraBoardSprints listJiraFilters listJiraDashboards getJiraEntityProperty \
    searchJiraIssuesUsingJql getJiraWorkflows getJiraScreen getJiraAlignTerminology \
    describeJiraAlignItemType getJiraAlignItem getJiraAlignAcceptanceCriteria \
    getJiraAlignBenefitsAndApprovers listJiraAlignItems getConfluenceContent \
    listConfluenceContent listConfluenceSpaces getConfluenceSpace getConfluenceSpaceInstructions \
    getConfluencePersonalSpace listConfluenceComments getConfluenceComment \
    getConfluenceContentSuggestions getConfluenceContentLabels \
    listConfluenceAvailableContentStatuses listConfluenceContentVersions \
    getConfluenceContentVersion listConfluenceAttachments getConfluenceAttachment \
    getConfluenceContentPermissions getConfluenceContentRestrictionState \
    getConfluencePublicLinkStatus getConfluenceReactions getConfluenceTask listConfluenceTasks \
    listConfluenceTemplates getConfluenceTemplate getConfluenceMauiApp getConfluenceApproval \
    getConfluenceContentAnalytics searchConfluence getJsmOpsAlerts getJsmOpsScheduleInfo \
    getJsmOpsTeamInfo getJsmRequestResolverPlans searchJsmRequests getJsmRequest \
    getJsmRequestActionMetadata getJsmRequestCreationOptions getJsmRequestTypeFields \
    getJsmAgentAvailability listBitbucketWorkspaces getBitbucketRepository \
    getBitbucketRepoFileContent getBitbucketRepoPullRequest getBitbucketRepoPullRequestDiff \
    listBitbucketRepoPullRequestComments listBitbucketRepoPipelines \
    getBitbucketRepoPipelineStepLog listMyBitbucketPullRequests listBitbucketRepoDeployments \
    getTeamworkGraphContext getTeamworkGraphObject getPeopleInfo getWorkPortfolio \
    getWorkActivity getPullRequests getCollaborators search searchCode getCodeFile \
    listCodeDirectory getCodeSymbol getAssetsObject getAssetsObjectsById listAssetsObjectSchemas \
    queryAssetsObjects queryAssetsObjectsUsingAql queryAssetsObjectTypes searchAssetsObjects \
    getLoomObjectsContent listLoomObjects getLoomVideoDownloadUrl searchGoals getGoal \
    getGoalTypes searchProjects getProject searchTeams getTeam searchFocusAreas getFocusArea \
    getAsk searchAsks getTalentUser getCapacityPlanAllocations searchInsightsResources \
    queryInsightsSql getArtifact listArtifacts getConfluenceSpaces getConfluencePage \
    getPagesInConfluenceSpace getConfluencePageFooterComments getConfluencePageInlineComments \
    getConfluencePageDescendants searchConfluenceUsingCql getTransitionsForJiraIssue \
    getJiraIssueRemoteIssueLinks getVisibleJiraProjects getJiraProjectIssueTypesMetadata \
    getIssueLinkTypes fetch slack_read_canvas slack_search_public \
    slack_search_public_and_private slack_search_channels slack_search_users slack_search_emoji \
    slack_read_channel slack_read_thread slack_read_file slack_read_user_profile \
    slack_list_channel_members slack_list_user_channels slack_list_pins slack_get_reactions \
    slack_list_emoji";

const REAL_WRITES: &str = "\
    executeRead executeWrite executeDestructive submitMcpFeedback createJiraIssue editJiraIssue \
    transitionJiraIssue addOrEditJiraIssueComment addOrEditJiraIssueWorklog createJiraIssueLink \
    manageJiraProjectVersion manageJiraProjectVersionRelatedWork manageJiraSprint \
    createJiraBoard watchJiraIssue uploadAttachmentToJiraIssue editJiraEntityProperty \
    createJiraIssueRemoteIssueLink convertJiraIssueHierarchy deleteJiraIssue deleteJiraComment \
    deleteJiraIssueAttachment createJiraProject updateJiraProject updateJiraScreen \
    createJiraAlignItem updateJiraAlignItem addCommentToJiraIssue addWorklogToJiraIssue \
    createIssueLink createConfluencePage updateConfluencePage createConfluenceFooterComment \
    createConfluenceInlineComment createConfluenceContent updateConfluenceContent \
    createConfluenceSpace setConfluenceSpaceInstructions copyConfluenceContent \
    moveConfluenceContent archiveConfluenceContent unarchiveConfluenceContent \
    restoreConfluenceContentVersion convertConfluenceContentMode setConfluenceContentStatus \
    createConfluenceComment updateConfluenceComment updateConfluenceCommentResolution \
    addConfluenceContentSuggestions createConfluenceAttachment addLabelsToConfluenceContent \
    addConfluenceReaction removeConfluenceReaction addConfluenceContentPermissions \
    removeConfluenceContentPermissions replaceConfluenceContentPermissions \
    setConfluenceContentRestrictionState enableConfluencePublicLink disableConfluencePublicLink \
    completeConfluenceTask reopenConfluenceTask starConfluenceContent unstarConfluenceContent \
    starConfluenceSpace unstarConfluenceSpace watchConfluenceContent unwatchConfluenceContent \
    watchConfluenceSpace unwatchConfluenceSpace watchConfluenceLabel unwatchConfluenceLabel \
    createConfluenceInfographicForPage editConfluenceInfographicForPage createConfluenceMauiApp \
    editConfluenceMauiApp manageConfluenceApproval updateJsmOpsAlert \
    approveJsmRequestResolverPlans transitionJsmRequest createJsmRequest \
    decideJsmRequestApproval setJsmAgentAvailability createBitbucketRepoPullRequest \
    updateBitbucketRepoPullRequest mergeBitbucketRepoPullRequest approveBitbucketRepoPullRequest \
    requestChangesOnBitbucketRepoPullRequest declineBitbucketRepoPullRequest \
    addBitbucketRepoPullRequestComment resolveBitbucketRepoPullRequestComment \
    reopenBitbucketRepoPullRequestComment createBitbucketRepoPullRequestTask \
    setBitbucketRepoPullRequestTaskState createBitbucketRepoBranch createBitbucketRepoCommit \
    runBitbucketRepoPipeline addTeamworkGraphContext addLoomInteraction updateLoomObjectMetadata \
    updateLoomObjectVisibility shareLoomObject createLoomObjectUpload publishLoomObject \
    createLoomObjectFolder moveLoomObjectToFolder recoverLoomVideo manageGoalAccess \
    manageProjectAccess addConnectionsToGoals createTeam updateTeam linkToFocusArea \
    manageFocusAreaTags manageStarred manageFollowers duplicateAsk manageFocusComment createAsk \
    createArtifactsUpload publishArtifact shareArtifact revokeArtifactShare slack_send_message \
    slack_schedule_message slack_create_canvas slack_update_canvas slack_send_message_draft \
    slack_add_reaction slack_add_reactions slack_create_conversation slack_pin_message \
    slack_unpin_message slack_complete_file_upload slack_get_file_upload_url slack_create_todo \
    slack_update_todo slack_create_list slack_update_list";

#[test]
fn real_servers_reads_pass_and_their_writes_do_not() {
    for tool in REAL_READS.split(' ') {
        assert!(mcp_reads(tool, None), "{tool}");
    }
    for tool in REAL_WRITES.split(' ') {
        assert!(!mcp_reads(tool, None), "{tool}");
    }
}

#[test]
fn a_read_word_counts_only_where_the_verb_goes() {
    for tool in [
        "change_status",
        "toggle_view",
        "deleteuser_info",
        "dismiss_search",
        "notify_list",
        "make_list",
        "refund_lookup",
        "ban_and_show",
        "list_and_ban",
        "check_in",
        "sign_query",
        "slack_toggle_view",
        "view_post",
        "getURLDelete",
        "jira",
        "user_info_wipe",
    ] {
        assert!(!mcp_reads(tool, None), "{tool}");
    }
    for tool in [
        "whoami",
        "git_status",
        "check_status",
        "notion-memory-search",
        "pull_request_read",
        "channels_list",
        "getHTMLPage",
        "JiraGetIssue",
        "get_issue_by_id_or_key",
    ] {
        assert!(mcp_reads(tool, None), "{tool}");
    }
}

#[test]
fn arguments_can_make_a_read_a_write() {
    for (tool, args) in [
        ("fetch", json!({"url": "https://x.test", "method": "GET"})),
        (
            "fetch",
            json!({"url": "https://x.test", "method": "head", "body": null}),
        ),
        (
            "issue_read",
            json!({"method": "get_comments", "issue_number": 1}),
        ),
        (
            "getJiraIssue",
            json!({"cloudId": "c", "issueIdOrKey": "A-1", "fields": ["status"]}),
        ),
        (
            "search",
            json!({"query": "how do I delete a page; and drop it"}),
        ),
        ("slack_search_public", json!({"query": "set up from:@me"})),
        (
            "query-docs",
            json!({"libraryId": "/a/b", "query": "How do I delete a row?"}),
        ),
        (
            "queryAssetsObjectsUsingAql",
            json!({"aql": "objectType = \"Host\""}),
        ),
        (
            "query_prometheus",
            json!({"expr": "rate(http_requests_total[5m])"}),
        ),
        (
            "notion-query-data-sources",
            json!({"data": {"mode": "sql", "query": "select * from \"c\""}}),
        ),
    ] {
        assert!(mcp_reads(tool, Some(&args)), "{tool} {args}");
    }
    for (tool, args) in [
        ("fetch", json!({"url": "https://x.test", "method": "POST"})),
        ("get_url", json!({"request": {"httpMethod": "DELETE"}})),
        ("fetch", json!({"url": "https://x.test", "body": {"a": 1}})),
        (
            "fetch",
            json!({"headers": {"X-HTTP-Method-Override": "PUT"}}),
        ),
        ("issue_read", json!({"method": "close"})),
        ("query", json!({"query": "db.users.deleteMany({})"})),
        ("query", json!({"command": "FLUSHALL"})),
        ("query_db", json!({"text": "MATCH (n) DETACH DELETE n"})),
        ("query_db", json!({"query": "frobnicate everything"})),
        (
            "read_neo4j_cypher",
            json!({"query": "MATCH (n) SET n.x = 1"}),
        ),
    ] {
        assert!(!mcp_reads(tool, Some(&args)), "{tool} {args}");
    }
}
