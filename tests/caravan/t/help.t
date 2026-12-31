# caravan: every main CLI command has help, outside a project too (PER-18)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $app = cli();

for my $cmd (qw(init install add remove update prune diff test-deps list audit tree info package exec run perl), "lib install", "lib info", "tool upgrade", "perl install", "audit fix", "audit ack") {
    my @cmd = split / /, $cmd;
    $app->run_ok(@cmd, "--help");
    like $app->stdout, qr/^Usage: caravan \Q$cmd\E\b/m, "$cmd --help";
    my $help = $app->stdout;
    $app->run_ok("help", @cmd);
    is $app->stdout, $help, "caravan help $cmd says the same (stdout isn't a terminal: no man page)";
    $app->run_ok(@cmd, "-h");
    my $short = $app->stdout;
    like $short, qr/^Usage: caravan \Q$cmd\E\b/m, "$cmd -h";
    cmp_ok length($short), '<', length($help), "$cmd -h is the short one";
    unlike $short, qr/^Examples:/m, "without the examples";
}

# the summary comes first, then the usage, the options and the examples
$app->run_ok("add", "--help");
like $app->stdout, qr/\AAdd requirements .*^Usage: caravan add .*^Options:.*^Examples:\n  caravan add Plack/ms, "caravan add --help's layout";

# options taken out before clap parses are listed too
for my $cmd (["test-deps"], ["package"], ["diff"], ["tool", "install"]) {
    $app->run_ok(@$cmd, "--help");
    like $app->stdout, qr/^  -i, --index <URL>/m, "@$cmd --help lists -i";
}
$app->run_ok("test-deps", "-h");
like $app->stdout, qr/^  -q, --quiet/m, "test-deps -h lists -q";
like $app->stdout, qr/^      --frozen +With lock-test-deps: fail on a test requirement that isn't pinned$/m, "and --frozen";
like $app->stdout, qr/^  -v, --verbose/m, "and -v";

# the aliases' help is their own short page: what each keeps, and the main-CLI command
for my $fe (qw(cpanm cpm carton carmel)) {
    $app->run_ok("help", $fe);
    like $app->stdout, qr{^caravan $fe - an? \w+ alias}im, "caravan help $fe";
    like $app->stdout, qr{^  \S.* +caravan (?:lib )?install}m, "with the main-CLI forms";
    $app->run_ok($fe, "--help");
    is $app->stdout, do { $app->run("help", $fe); $app->stdout }, "caravan $fe --help is the same page";
}

# a word past a command, or a command that isn't there, is a usage error
$app->run("help", "install", "bogus");
is $app->exit_code, 2, "caravan help install bogus is a usage error";
like $app->stderr, qr/^error: unexpected argument 'bogus' found/, "and says so";
$app->run("perl", "bogus", "--help");
is $app->exit_code, 2, "caravan perl bogus --help too";
like $app->stderr, qr/^error: unrecognized subcommand 'bogus'\n\nUsage: caravan perl /, "with perl's usage";
$app->run_ok("help", "rm");
like $app->stdout, qr/^Usage: caravan remove /m, "caravan help rm is remove's";
$app->run_ok("help", "i");
like $app->stdout, qr/^Usage: caravan install /m, "caravan help i is install's";
$app->run_ok("carton", "help");
like $app->stdout, qr/^caravan carton - a Carton alias/m, "caravan carton help is the alias's page";

# -q before --help, outside a project; -h is the short help after -q too
for my $cmd (qw(test-deps diff)) {
    $app->run_ok($cmd, "-q", "--help");
    like $app->stdout, qr/^Examples:/m, "$cmd -q --help is the long help";
    $app->run_ok($cmd, "-q", "-h");
    unlike $app->stdout, qr/^Examples:/m, "$cmd -q -h the short one";
}
$app->run_ok("-q", "test-deps", "-h");
unlike $app->stdout, qr/^Examples:/m, "caravan -q test-deps -h too";

# git help's way: a man page
my $man = $app->dir->child("man");
$app->run_ok("generate", "man", "$man");
ok -f $man->child("man1/caravan-$_.1"), "caravan-$_.1" for qw(add install lib-install perl-pin tool-upgrade);
ok -f $man->child("man1/caravan.1"), "caravan.1";
ok -f $man->child("man5/caravan-toml.5"), "caravan-toml.5";
ok -f $man->child("man7/caravan-env.7"), "caravan-env.7";
ok !-e $man->child("man1/caravan-cpanm.1"), "no page for a front end";

# PER-189: install's help says what --local keeps and what it doesn't
$app->run_ok("install", "--help");
like $app->stdout, qr/aren't\s+remembered:\s+a\s+later\s+caravan\s+install\s+copies\s+the\s+runtime\s+requirements\s+again/, "--with-test isn't remembered";
like $app->stdout, qr/replaces\s+local\/lib\/perl5\s+as\s+a\s+whole,\s+so\s+files\s+you\s+add\s+there\s+by\s+hand\s+are\s+lost/, "local/lib/perl5 is caravan's";
like $app->stdout, qr/Files\s+next\s+to\s+lib\/,\s+bin\/\s+and\s+man\/\s+are\s+kept\.\s+Once\s+Caravan\s+has\s+filled\s+local\/,\s+files\s+you\s+add\s+in\s+local\/bin\s+or\s+local\/man\s+are\s+kept\s+too/, "the rest is kept";
like $app->stdout, qr/^\s+--local\b/m, "--local is listed";
unlike $app->stdout, qr/--rollout|--local-lib|^\s+-L\b/m, "and -L DIR isn't (PER-207)";

# the settings pages: caravan-env(7) and caravan-toml(5) as text, with the build shortcuts
$app->run_ok("help", "env");
like $app->stdout, qr/\Acaravan-env - .*^  CARAVAN_DISABLE\n.*^        make-j +Caravan passes `-jN`/ms, "caravan help env lists CARAVAN_DISABLE's names";
$app->run_ok("help", "toml");
like $app->stdout, qr/\Acaravan-toml - .*^  install.disable\n.*^        mm-noop +If a Makefile/ms, "caravan help toml lists install.disable's";
$app->run("help", "env", "bogus");
is $app->exit_code, 2, "caravan help env bogus is a usage error";

done_testing;
