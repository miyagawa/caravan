# caravan skill prints the skill file for coding agents; caravan skill install points
# Claude Code and the agents that read ~/.agents/skills at it
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
my $home = $app->dir->child("home");
$home->mkpath;
local $ENV{HOME} = "$home";
delete local $ENV{CLAUDE_CONFIG_DIR};

$app->run_ok("skill");
my $skill = $app->stdout;
like $skill, qr/\A---\nname: caravan\ndescription: \S.*\n---\n/, "starts with the frontmatter agents read";
$app->run_ok("--version");
my ($version) = $app->stdout =~ /^caravan (\S+)$/m;
like $skill, qr/\Q($version)\E/, "names this version";
like $skill, qr/^- `caravan install`: /m, "lists the commands";
like $skill, qr/^  - `caravan lib install`: /m, "and their subcommands";
unlike $skill, qr/`caravan (?:cpanm|cpm|carton|carmel)`/, "but not the aliases";
$app->run_ok("skill", "show");
is $app->stdout, $skill, "caravan skill show prints the same";

$app->run_ok("-h");
like $app->stdout, qr/^Coding agent\? Run caravan skill, unless its skill is already loaded\.$/m, "caravan -h points agents at it";
$app->run_ok("--help");
like $app->stdout, qr/^Coding agent\? Run caravan skill/m, "caravan --help too";

# into the home directory, for Claude Code and for ~/.agents/skills
$app->run_ok("skill", "install");
my @files = map $home->child($_, "skills/caravan/SKILL.md"), ".claude", ".agents";
for my $f (@files) {
    ok -f $f, "wrote $f";
    like $f->slurp, qr/\A---\nname: caravan\ndescription: \S.*\n---\n.*^caravan skill$/ms, "a pointer that runs caravan skill";
}
like $app->stderr, qr{^Installed the skill for Claude Code: ~[/\\]\.claude[/\\]skills[/\\]caravan[/\\]SKILL\.md$}m, "says where";
$app->run_ok("skill", "install");
like $app->stderr, qr/^Up to date for Claude Code: /m, "again: nothing to change";

# CLAUDE_CONFIG_DIR moves Claude Code's
{
    local $ENV{CLAUDE_CONFIG_DIR} = $home->child("claude-config")->stringify;
    $app->run_ok("skill", "install");
    ok -f $home->child("claude-config/skills/caravan/SKILL.md"), "into CLAUDE_CONFIG_DIR/skills";
}

# a skill caravan didn't write stays, unless --force, and the other file stays as it was too
$files[0]->remove;
$files[1]->spew("my own\n");
$app->run_fails("skill", "install");
ok !-e $files[0], "checks both files before it writes either";
is $files[1]->slurp, "my own\n", "leaves the one it didn't write";
$files[1]->spew("> <!-- Written by caravan skill install. Run it again to update this file. -->\n");
$app->run_fails("skill", "install");
like $files[1]->slurp, qr/\A> /, "quoting the marker line doesn't make it caravan's";
$app->run_ok("skill", "install", "--force");
$files[0]->spew("my own\n");
$app->run_fails("skill", "install");
like $app->stderr, qr/^error: .*didn't write: to replace it, pass --force/m, "refuses to replace it";
is $files[0]->slurp, "my own\n", "and leaves it";
$app->run_ok("skill", "install", "--force");
like $files[0]->slurp, qr/^caravan skill$/m, "--force replaces it";

# --project: into the project's directory
$app->run_fails("skill", "install", "--project");
like $app->stderr, qr/^error: no cpanfile here/m, "--project needs a project";
$app->write_cpanfile("");
$app->dir->child("lib")->mkpath;
$app->run_in_dir("lib", "skill", "install", "--project");
is $app->exit_code, 0, "from a subdirectory of the project";
ok -f $app->dir->child($_, "skills/caravan/SKILL.md"), "$_/skills/caravan in the project" for ".claude", ".agents";
ok !-e $app->dir->child("lib/.claude"), "not in the subdirectory";

$app->run("skill", "bogus");
is $app->exit_code, 2, "an unknown subcommand is a usage error";

done_testing;
