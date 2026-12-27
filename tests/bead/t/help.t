# bead: every main CLI command has help, outside a project too (PER-18)
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';


my $bead = Bead::Test::bead_bin();
my $app = cli();

for my $cmd (qw(init install add remove update diff test-deps list audit tree show package exec run perl), "lib install", "tool upgrade", "perl install") {
    my @cmd = split / /, $cmd;
    $app->cmd_ok($bead, @cmd, "--help");
    like $app->stdout, qr/^Usage: bead \Q$cmd\E\b/m, "$cmd --help";
    my $help = $app->stdout;
    $app->cmd_ok($bead, "help", @cmd);
    is $app->stdout, $help, "bead help $cmd says the same (stdout isn't a terminal: no man page)";
    $app->cmd_ok($bead, @cmd, "-h");
    my $short = $app->stdout;
    like $short, qr/^Usage: bead \Q$cmd\E\b/m, "$cmd -h";
    cmp_ok length($short), '<', length($help), "$cmd -h is the short one";
    unlike $short, qr/^Examples:/m, "without the examples";
}

# the summary comes first, then the usage, the options and the examples
$app->cmd_ok($bead, "add", "--help");
like $app->stdout, qr/\AAdd requirements .*^Usage: bead add .*^Options:.*^Examples:\n  bead add Plack/ms, "bead add --help's layout";

# options taken out before clap parses are listed too
for my $cmd (["test-deps"], ["package"], ["diff"], ["tool", "install"]) {
    $app->cmd_ok($bead, @$cmd, "--help");
    like $app->stdout, qr/^  -i, --index <URL>/m, "@$cmd --help lists -i";
}
$app->cmd_ok($bead, "test-deps", "-h");
like $app->stdout, qr/^  -q, --quiet/m, "test-deps -h lists -q";
like $app->stdout, qr/^  -v, --verbose/m, "and -v";

# the front ends' help is their own short page
for my $fe (qw(cpanm cpm carton carmel)) {
    $app->cmd_ok($bead, "help", $fe);
    like $app->stdout, qr{^See the \w+ documentation for everything else}m, "bead help $fe";
}

# a word past a command, or a command that isn't there, is a usage error
$app->cmd($bead, "help", "install", "bogus");
is $app->exit_code, 2, "bead help install bogus is a usage error";
like $app->stderr, qr/^error: unexpected argument 'bogus' found/, "and says so";
$app->cmd($bead, "perl", "bogus", "--help");
is $app->exit_code, 2, "bead perl bogus --help too";
like $app->stderr, qr/^error: unrecognized subcommand 'bogus'\n\nUsage: bead perl /, "with perl's usage";
$app->cmd_ok($bead, "help", "rm");
like $app->stdout, qr/^Usage: bead remove /m, "bead help rm is remove's";
$app->cmd($bead, "carton", "help", "help");
is $app->exit_code, 1, "carton help help: Carton has no page for it";
like $app->stderr, qr/^No documentation found for help$/m;

# -q before --help, outside a project; -h is the short help after -q too
for my $cmd (qw(test-deps diff)) {
    $app->cmd_ok($bead, $cmd, "-q", "--help");
    like $app->stdout, qr/^Examples:/m, "$cmd -q --help is the long help";
    $app->cmd_ok($bead, $cmd, "-q", "-h");
    unlike $app->stdout, qr/^Examples:/m, "$cmd -q -h the short one";
}
$app->cmd_ok($bead, "-q", "test-deps", "-h");
unlike $app->stdout, qr/^Examples:/m, "bead -q test-deps -h too";

# git help's way: a man page
my $man = $app->dir->child("man");
$app->cmd_ok($bead, "generate", "man", "$man");
ok -f $man->child("man1/bead-$_.1"), "bead-$_.1" for qw(add install lib-install perl-pin tool-upgrade);
ok -f $man->child("man1/bead.1"), "bead.1";
ok -f $man->child("man5/bead-toml.5"), "bead-toml.5";
ok -f $man->child("man7/bead-env.7"), "bead-env.7";
ok !-e $man->child("man1/bead-cpanm.1"), "no page for a front end";

# PER-189: install's help says what --local keeps and what it doesn't
$app->cmd_ok($bead, "install", "--help");
like $app->stdout, qr/aren't remembered: a later bead install copies the runtime requirements again/, "--with-test isn't remembered";
like $app->stdout, qr/replaces local\/lib\/perl5 as a\s+whole, so files you add there by hand are lost/, "local/lib/perl5 is bead's";
like $app->stdout, qr/Files you add in local\/bin or\s+local\/man, and files next to lib\/, bin\/ and man\/, are kept/, "the rest is kept";
like $app->stdout, qr/^\s+--local\b/m, "--local is listed";
unlike $app->stdout, qr/--rollout|--local-lib|^\s+-L\b/m, "and -L DIR isn't (PER-207)";

done_testing;
