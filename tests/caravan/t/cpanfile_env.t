# caravan: CARAVAN_CPANFILE names the cpanfile for the project commands, as --cpanfile does;
# --cpanfile wins over it, an empty value is unset, and a missing file is an error that names
# the variable. A script's own environment (run --script) and the aliases don't use it.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
$app->cmd_ok("git", "init", "-q", ".");
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->write_file("cpanfile.dev", "requires 'Class::Tiny';\n");
my $probe = 'print join(",", map { eval "require $_; 1" ? $_ : () } qw(Try::Tiny Class::Tiny)), "\n"';

{
    local $ENV{CARAVAN_CPANFILE} = "cpanfile.dev";
    $app->run("install");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^Using cpanfile\.dev \(from CARAVAN_CPANFILE\)$/m, "install says which cpanfile";
    ok $app->dir->child('cpanfile.dev.snapshot')->exists, "install writes FILE.snapshot";
    $app->run("install", "-q");
    unlike $app->stderr, qr/^Using /m, "... but not with -q";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "... and not cpanfile.snapshot";
    $app->run("exec", "perl", "-e", $probe);
    is $app->stdout, "Class::Tiny\n", "exec has FILE's modules";
    is $app->stderr, "", "and says nothing";
    $app->run("run", "-e", $probe);
    is $app->stdout, "Class::Tiny\n", "so does run";
    $app->run("list");
    like $app->stdout, qr/^Class::Tiny /m, "list lists FILE's";

    $app->run("install", "--cpanfile", "cpanfile");
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->stderr, qr/^Using /m, "no notice when --cpanfile names it";
    $app->run("exec", "--cpanfile", "cpanfile", "perl", "-e", $probe);
    is $app->stdout, "Try::Tiny\n", "--cpanfile wins";

    # what exec starts inherits the variable as it was: --cpanfile doesn't change it
    $app->run("exec", "--cpanfile", "cpanfile", "perl", "-e", 'print "$ENV{CARAVAN_CPANFILE}\n"');
    is $app->stdout, "cpanfile.dev\n", "exec --cpanfile leaves the variable as it was";

    $app->write_file("tool.pl", "print qq{tool\\n};\n");
    $app->run("run", "--script", "tool.pl");
    is $app->exit_code, 0, "run --script ignores it" or diag $app->stderr;
    is $app->stdout, "tool\n";
}
{
    local $ENV{CARAVAN_CPANFILE} = "";
    $app->run("exec", "perl", "-e", $probe);
    is $app->stdout, "Try::Tiny\n", "an empty value is unset";
}
{
    local $ENV{CARAVAN_CPANFILE} = "cpanfile.nope";
    $app->run("exec", "perl", "-e", $probe);
    is $app->exit_code, 2;
    like $app->stderr, qr{^error: CARAVAN_CPANFILE=cpanfile\.nope: there's no \S+/cpanfile\.nope\. Unset CARAVAN_CPANFILE, or pass --cpanfile FILE$}m, "a missing file names the variable";
    $app->run("run", "--script", "tool.pl");
    is $app->exit_code, 0, "run --script doesn't look at it" or diag $app->stderr;
    $app->write_file("shebang.pl", "#!/usr/bin/env -S caravan run --script\nprint qq{shebang\n};\n");
    $app->run("run", "./shebang.pl");
    is $app->exit_code, 0, "nor does a caravan run --script tool" or diag $app->stderr;
    is $app->stdout, "shebang\n";
    $app->run("carmel", "exec", "perl", "-e", $probe);
    is $app->exit_code, 0, "the aliases don't read it" or diag $app->stderr;
    is $app->stdout, "Try::Tiny\n";
}

done_testing;
