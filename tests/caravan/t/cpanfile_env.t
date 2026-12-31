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

    # run's own install says nothing; the notice is the typed command's
    $app->write_file("cpanfile.dev", "requires 'Class::Tiny';\nrequires 'Try::Tiny';\n");
    $app->run("run", "-e", $probe);
    is $app->stdout, "Try::Tiny,Class::Tiny\n", "run installs what changed" or diag $app->stderr;
    unlike $app->stderr, qr/^Using /m, "... without the notice";
    $app->write_file("cpanfile.dev", "requires 'Class::Tiny';\n");
    $app->run("install");
    is((() = $app->stderr =~ /^Using /mg), 1, "install says it once");
    $app->run("prune");
    is $app->exit_code, 0, "prune prunes FILE.snapshot" or diag $app->stderr;
    like $app->stderr, qr/^Using cpanfile\.dev \(from CARAVAN_CPANFILE\)$/m, "... and says which cpanfile";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "... not cpanfile.snapshot";
    {
        local $ENV{CARAVAN_CPANFILE} = "cpanfile.new";
        $app->write_file("cpanfile.new", "requires 'Class::Tiny';\n");
        for my $cmd (qw(prune update)) {
            $app->run($cmd);
            like $app->stderr, qr/^error: there's no cpanfile\.new\.snapshot to /m, "$cmd names the snapshot it looked for" or diag $app->stderr;
        }
        $app->dir->child("cpanfile.new")->remove;
    }

    # add --help shows its help, whatever the variable names
    {
        local $ENV{CARAVAN_CPANFILE} = "cpanfile.nope";
        $app->run("add", "--help");
        is $app->exit_code, 0, "add --help with a missing file" or diag $app->stderr;
    }

    # an absolute path outside the current directory is shown whole
    $app->dir->child('t')->mkpath;
    {
        local $ENV{CARAVAN_CPANFILE} = $app->dir->realpath->child('cpanfile.dev')->stringify;
        $app->run_in_dir("t", "install");
        like $app->stderr, qr{^Using \S+/cpanfile\.dev \(from CARAVAN_CPANFILE\)$}m, "elsewhere, the notice shows the path" or diag $app->stderr;
    }
    $app->run("list");
    like $app->stdout, qr/^Class::Tiny /m, "list lists FILE's";

    $app->run("install", "--cpanfile", "cpanfile");
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->stderr, qr/^Using /m, "no notice when --cpanfile names it";
    $app->run("exec", "--cpanfile", "cpanfile", "perl", "-e", $probe);
    is $app->stdout, "Try::Tiny\n", "--cpanfile wins";

    # what exec and run start get the cpanfile the run used, as an absolute path
    my $child = 'print "$ENV{CARAVAN_CPANFILE}\n"';
    my $root = $app->dir->realpath;
    $app->run("exec", "perl", "-e", $child);
    is $app->stdout, "$root/cpanfile.dev\n", "exec hands the variable on, absolute";
    $app->run("exec", "--cpanfile", "cpanfile", "perl", "-e", $child);
    is $app->stdout, "$root/cpanfile\n", "--cpanfile's file when the flag overrides it";
    $app->run("run", "-e", $child);
    is $app->stdout, "$root/cpanfile.dev\n", "so does run";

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
    delete local $ENV{CARAVAN_CPANFILE};
    $app->run("exec", "--cpanfile", "cpanfile.dev", "perl", "-e", 'print defined $ENV{CARAVAN_CPANFILE} ? "set\n" : "unset\n"');
    is $app->stdout, "unset\n", "unset, exec --cpanfile doesn't set it";
}
{
    local $ENV{CARAVAN_CPANFILE} = "cpanfile.dev";
    $app->dir->child('t')->mkpath;
    $app->run_in_dir("t", "list");
    is $app->exit_code, 2;
    like $app->stderr, qr{there's no \S+/t/cpanfile\.dev\. Unset CARAVAN_CPANFILE, or pass --cpanfile FILE\. A relative path is from the current directory: to use it from a subdirectory, export an absolute one, such as CARAVAN_CPANFILE="\$PWD/cpanfile\.dev" in the project$}m, "in a subdirectory, the error says to export an absolute path";
}
{
    local $ENV{CARAVAN_CPANFILE} = "cpanfile.nope";
    $app->run("exec", "perl", "-e", $probe);
    is $app->exit_code, 2;
    like $app->stderr, qr{^error: CARAVAN_CPANFILE=cpanfile\.nope: there's no \S+/cpanfile\.nope\. Unset CARAVAN_CPANFILE, or pass --cpanfile FILE\. A relative path is from the current directory}m, "a missing file names the variable";
    $app->run("run", "--script", "tool.pl");
    is $app->exit_code, 0, "run --script doesn't look at it" or diag $app->stderr;
    $app->write_file("shebang.pl", "#!/usr/bin/env -S caravan run --script\nprint qq{shebang\n};\n");
    $app->run("run", "./shebang.pl");
    is $app->exit_code, 0, "nor does a caravan run --script tool" or diag $app->stderr;
    is $app->stdout, "shebang\n";
    $app->run("carmel", "exec", "perl", "-e", $probe);
    is $app->exit_code, 0, "the aliases don't read it" or diag $app->stderr;
    is $app->stdout, "Try::Tiny\n";
    {
        local $ENV{CARAVAN_CPANFILE} = "keep-me";
        local $ENV{PERL_CARMEL_CPANFILE} = "cpanfile.dev";
        $app->run("carmel", "exec", "perl", "-e", 'print "$ENV{CARAVAN_CPANFILE}\n"');
        is $app->stdout, "keep-me\n", "nor change it for what they run" or diag $app->stderr;
    }
}

done_testing;
