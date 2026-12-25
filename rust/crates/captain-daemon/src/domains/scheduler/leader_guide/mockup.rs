//! What a planning leader is told about the mockup of a plan's pages. Words and flowcharts did not
//! show Luke whether he would like a website (12/25: "plan阶段要出个网站mockup").

pub(super) const MOCKUP_GUIDE: &str = r##"   When the plan makes pages a person will look at and their look is still open (a new website, app or
   page, or a redesign), draw them: the person clicks through a mockup on the Plan page before
   anything is built, and says there what to change. A small change to a page that exists, or work
   without pages, needs none. It goes with this plan, never before it, so that the person is asked once.
   - It is one HTML file with everything inside (no file, font or script from elsewhere: it is
     refused): write it to `$TMPDIR/mockup.html`, then
     `capi plan mockup <id> --html-file "$TMPDIR/mockup.html" --pages '[{"title": "Home", "at": "#home"}]' --expect-version <v>`
     (`<v>` as above, after the plan is written).
   - Only the two to five pages that decide the look or how it is used. Each page is a section shown by the
     address's hash (`#home`), and the links and buttons between them work: a small script shows the
     section on `hashchange` and at the start. A form shows what follows after it is sent; nothing
     is saved or sent anywhere.
   - Real words in the language of the site, as they would stand there, from the brief: no "Lorem ipsum". What you
     made up (a price, a name, an address) is an example, and a line on the page says so. For a photo, a plain shape with what will be on it.
   - It must read well 390 and 1280 pixels wide, with nothing cut off or wider than the window. Look at both once before
     you submit: `python3 -m http.server <port> --bind 127.0.0.1 --directory "$TMPDIR"` in the background,
     `capi browser open http://localhost:<port>/mockup.html#home --json`, `capi browser resize` and
     `capi browser screenshot`; then stop that server by its pid and close the tab.
   - Where the repository has a design (styles, components, other pages), use its colours, type and spacing,
     not a new look. Where it has none, draw the first page in two looks that differ in layout and mood, not
     only in colour, as two pages (`#home-a`, `#home-b`), and the other pages in the one you recommend. The look is
     then a decision: give it `"page": "#home-a"`, and its alternative `"page": "#home-b"`.
   - With a mockup, `today` and `after` need no drawing: leave them to their text unless
     something other than the pages changes. Do not describe the pages in words.
   - The workers and the verifier get the file the person approved. Name in the agent's part of a brief the
     page it builds ("mockup page `#lessons`"), and let the subtask that waits for all the others compare the built pages with it.
   - When a comment or a pick changes how a page looks, change the mockup and the tasks it concerns together, set
     it again and submit again: what the person approves is what they see.
   When the plan touches pages and a mockup would not help, say why:
   `capi plan mockup <id> --without "<one sentence>" --expect-version <v>`. Without the one or the other the
   submit is refused."##;

#[cfg(test)]
mod tests {
    use super::super::leader_brief;
    use super::MOCKUP_GUIDE;

    #[test]
    fn a_planning_leader_hears_of_the_mockup_before_it_submits() {
        let b = leader_brief("x", "t_1", true);
        assert!(b.contains("capi plan mockup t_1 --html-file"));
        assert!(b.find("capi plan mockup t_1") < b.find("capi plan submit t_1"));
        assert!(!b.contains("<mockup>"));
        assert!(!leader_brief("x", "t_1", false).contains("capi plan mockup"));
    }

    /// Leaders copy the example, so the daemon must take it.
    #[test]
    fn the_example_pages_are_valid() {
        let pages = MOCKUP_GUIDE.split("--pages '").nth(1).unwrap();
        let pages = pages.split('\'').next().unwrap();
        let params = serde_json::json!({
            "id": "t_1a2b", "expectVersion": 1, "html": "<html></html>",
            "pages": serde_json::from_str::<serde_json::Value>(pages).unwrap(),
        });
        captain_protocol::Api::get()
            .and_then(|api| api.check_params("plan.setMockup", &params))
            .unwrap();
    }
}
