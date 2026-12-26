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
   - Draw the finished page, not a sketch of it: the built pages are held to it, so a plain mockup makes a plain
     site. A first screen with one strong picture and one thing to do, sizes of type that differ clearly, a few
     colours that fit the subject, sections that do not all look alike, styled buttons and fields.
   - Pictures that show the subject, where a site of this kind has them. First what the person has (the brief, the
     repository, their present site); else photos under a free licence, made small (1400 pixels wide, JPEG) and put
     into the file as `data:` by a short script (the whole file stays under 2 MB); where you can get none, a drawn SVG
     that could stay on the finished site. Never a grey box, an empty frame or a label like "photo here": the
     daemon refuses placeholder words. Do not ask the person for photos: the brief of the task that builds the page
     says which pictures it uses, from where, and which ones theirs can replace. Look at each picture before you
     use it: it fits what the words say (the person in it, the kind of thing), and its original is at least as
     wide as the space it fills, else it is blurred.
     When the person asks for visible placeholders, that wins: still a fitting picture, with a small tag on it in the
     page's own style ("example photo"), and a criterion that says so.
   - Real words in the language of the site, as they would stand there. Headings and descriptions are yours to write. What a
     visitor takes for a fact about the person or their business (a name, years of experience, a price, an address,
     a review, a recording said to be theirs) comes from the person, or you leave it out. Where the page needs it
     and nobody gave it, say in square brackets what goes there, in the type and size of the real thing ("[your name]",
     "[price] a lesson"). Never make one up that reads as true (a finished site said "Teacher Chen, twenty
     years of guitar"), nor show somebody else's video or portrait as theirs. `opening.after` says in one sentence what
     is still in brackets, and the task that builds the page keeps it in one file, for the person to fill in.
   - It must read well 390 and 1280 pixels wide, with nothing cut off or wider than the window, and show
     its content at once: nothing that appears only after an animation or a scroll. Set the mockup, then look at every
     page at both widths before you submit: `capi browser check home --mockup <id>` saves pictures of the page `#home`
     from top to bottom at 390 and 1280, and names broken pictures, console errors and what is too wide.
     After a fix set it again and look again.
   - Where the repository has a design (styles, components, other pages), use its colours, type and spacing,
     not a new look. Where it has none, draw the first page in two looks that differ in layout and mood, not
     only in colour, as two pages (`#home-a`, `#home-b`), and the other pages in the one you recommend. The look is
     then a decision: give it `"page": "#home-a"`, and its alternative `"page": "#home-b"`.
   - With a mockup, `today` and `after` need no drawing: leave them to their text unless
     something other than the pages changes. Do not describe the pages in words.
   - The workers and the verifier get the file the person approved. Name in the agent's part of a brief the
     page it builds ("mockup page `#lessons`").
   - The look is checked like everything else, so it needs criteria: one or two in each task that builds a page, for that
     page, which its worker compares while the others work, and two or three on this task for the whole, which the last
     check looks at. None in a task at the end: it would look at every page once more, one after the other.
     Each names a page of the mockup and what a screenshot shows: "At 1280 the first screen of the home page has the photo across the full width with the heading on it, as mockup page `#home`".
     Not "looks modern", which nobody can check. It must hold for the mockup itself: compare the two. For a page the
     mockup does not have (a sign-in, a list), name the page of the mockup whose style it follows. One of them: no page
     shows an empty frame, an unstyled button or field, or a made-up fact about the person as if it were true.
   - When a comment or a pick changes how a page looks, change the mockup and the tasks it concerns together, set
     it again and submit again: what the person approves is what they see. The pages share their styles, so a change for
     one can break another (a real leader broke the footer of three pages and wrote that they were unchanged): look at
     every page again at both widths, and say "unchanged" only of what you looked at. A quieter page still has a
     button for the one thing to do wherever the reader stops.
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
