import { Section, SectionHead } from "@/components/Section";
import { Shot } from "@/components/Shot";
import codeMap from "@/shots/code-map.webp";
import diff from "@/shots/diff.webp";
import timeline from "@/shots/timeline.webp";

export function GitLoop() {
  return (
    <>
      <Section id="git">
        <SectionHead center label="Git" title="Read the diff, stage it, ship it.">
          Side-by-side diffs with word-level highlights, then stage, commit, amend and push from the
          same window. Everything runs through your own git, so credentials, hooks and signing work
          as they do in your shell.
        </SectionHead>
        <div className="mt-14">
          <Shot
            src={diff}
            alt="Changed files on the left, a side-by-side diff of a TypeScript file in the center, and the branch list, commit history and commit details below."
            className="h-[340px] w-full max-w-none object-cover object-left-top sm:h-auto"
          />
        </div>

        <div className="mt-20 grid items-center gap-10 lg:grid-cols-[7fr_5fr] lg:gap-16">
          <Shot
            src={codeMap}
            sizes="(min-width: 1024px) 700px, 100vw"
            alt="Code map of the Gitpervisor repository. Files changed by one commit are lit up, with the 45 changed files listed beside the map."
          />
          <div>
            <h3 className="text-balance font-display text-3xl font-semibold leading-tight tracking-tight text-ink">
              See what an agent touched
            </h3>
            <p className="mt-4 text-pretty leading-relaxed text-muted">
              The code map draws your repository as one picture and lights up the files that changed:
              in your working tree, in a commit, over the last few days, or in a single Claude Code
              or Codex session.
            </p>
            <p className="mt-4 text-pretty leading-relaxed text-muted">
              Want agents kept apart? Create a worktree on a new branch and start one there.
            </p>
          </div>
        </div>
      </Section>

      <Section raised>
        <SectionHead label="Planning" title="Plan the work next to the code.">
          Tasks as a list, board, calendar, Gantt chart or table, stored on your computer. Turn on the
          built-in MCP server and your agents can read them; allow writes and they can add, update and
          comment. Both are off until you say so.
        </SectionHead>
        <div className="mt-12">
          <Shot
            src={timeline}
            alt="Gantt view of a storefront project: thirteen tasks as bars across December and January, with arrows between dependent tasks."
            className="h-[320px] w-full max-w-none object-cover object-left-top sm:h-auto"
          />
        </div>
      </Section>
    </>
  );
}
