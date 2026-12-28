# caravan: several cpanfiles in one project. `--cpanfile FILE` (caravan carmel: PERL_CARMEL_CPANFILE) picks
# one; each has its own FILE.snapshot and its own installed state (.caravan/env.json for the
# project's cpanfile, .caravan/projects/<name>/ for another), so switching back and forth
# reinstalls nothing and `caravan exec` never runs with the other file's modules. Two cpanfiles
# don't take over each other's rollout.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use JSON::PP;

my $caravan = Caravan::Test::caravan_bin();
my $notice = qr/^caravan run: .*; installing the project first/m;

sub project {
    my $app = cli();
    $app->cmd_ok("git", "init", "-q", ".");
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->write_file("cpanfile.dev", "requires 'Class::Tiny';\n");
    $app;
}

# what exec sees: which of the two modules load
my $probe = 'print join(",", map { eval "require $_; 1" ? $_ : () } qw(Try::Tiny Class::Tiny)), "\n"';

subtest 'alternating installs and execs' => sub {
    my $app = project();
    $app->run("install");
    is $app->exit_code, 0 or diag $app->stderr;
    $app->run("install", "--cpanfile", "cpanfile.dev");
    is $app->exit_code, 0 or diag $app->stderr;
    ok $app->dir->child('cpanfile.snapshot')->exists, "the default's snapshot";
    ok $app->dir->child('cpanfile.dev.snapshot')->exists, "and FILE.snapshot";
    ok $app->dir->child('.caravan/env.json')->exists, "the default's state in .caravan/";
    ok $app->dir->child('.caravan/projects/cpanfile.dev/env.json')->exists, "the other's in .caravan/projects/cpanfile.dev/";
    ok $app->dir->child('.caravan/projects/cpanfile.dev/Caravan/Setup.pm')->exists, "with its own Caravan/Setup.pm";
    my $default_env = $app->dir->child('.caravan/env.json')->slurp;
    my $dev_env = $app->dir->child('.caravan/projects/cpanfile.dev/env.json')->slurp;

    for my $round (1, 2) {
        $app->run("exec", "perl", "-e", $probe);
        is $app->stdout, "Try::Tiny\n", "round $round: exec has the default's modules";
        is $app->stderr, "", "... and nothing to warn about";
        $app->run("exec", "--cpanfile", "cpanfile.dev", "perl", "-e", $probe);
        is $app->stdout, "Class::Tiny\n", "round $round: exec --cpanfile has the other's";
        is $app->stderr, "";
        $app->run("exec", "--cpanfile=cpanfile.dev", "--", "perl", "-e", $probe);
        is $app->stdout, "Class::Tiny\n", "--cpanfile=FILE, then --";
        {
            local $ENV{PERL_CARMEL_CPANFILE} = "cpanfile.dev";
            $app->run("carmel", "exec", "perl", "-e", $probe);
            is $app->stdout, "Class::Tiny\n", "PERL_CARMEL_CPANFILE names it for caravan carmel";
            $app->run("exec", "perl", "-e", $probe);
            is $app->stdout, "Try::Tiny\n", "... and not for the main CLI";
        }

        $app->run("run", "-e", $probe);
        is $app->stdout, "Try::Tiny\n";
        unlike $app->stderr, $notice, "round $round: run doesn't reinstall the default";
        $app->run("run", "--cpanfile", "cpanfile.dev", "-e", $probe);
        is $app->stdout, "Class::Tiny\n";
        unlike $app->stderr, $notice, "... nor the other";

        $app->run("install", "--cpanfile", "cpanfile.dev");
        is $app->exit_code, 0;
        $app->run("install");
        is $app->exit_code, 0;
        is $app->dir->child('.caravan/env.json')->slurp, $default_env, "round $round: switching back leaves the default's state as it was";
        is $app->dir->child('.caravan/projects/cpanfile.dev/env.json')->slurp, $dev_env, "... and the other's";
    }

    $app->run("list", "--cpanfile", "cpanfile.dev");
    like $app->stdout, qr/Class::Tiny/, "list --cpanfile";
    unlike $app->stdout, qr/Try::Tiny/;
    $app->run("info", "--cpanfile", "cpanfile.dev", "Class::Tiny");
    is $app->exit_code, 0, "info --cpanfile" or diag $app->stderr;

    # add and remove edit the file named, and install it
    $app->run("add", "--cpanfile", "cpanfile.dev", "Hash::MultiValue");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->dir->child('cpanfile.dev')->slurp, qr/Hash::MultiValue/, "add --cpanfile edits that file";
    unlike $app->dir->child('cpanfile')->slurp, qr/Hash::MultiValue/, "... not the project's cpanfile";
    like $app->dir->child('cpanfile.dev.snapshot')->slurp, qr/Hash-MultiValue-/;
    unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/Hash-MultiValue-/;
    $app->run("exec", "perl", "-e", "require Hash::MultiValue");
    isnt $app->exit_code, 0, "the default's exec doesn't have it";
    $app->run("remove", "--cpanfile", "cpanfile.dev", "Hash::MultiValue");
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->dir->child('cpanfile.dev')->slurp, qr/Hash::MultiValue/, "remove --cpanfile";

    # a changed file: exec says which, and what to run
    $app->write_file("cpanfile.dev", "requires 'Class::Tiny';\nrequires 'Hash::MultiValue';\n");
    $app->run("exec", "--cpanfile", "cpanfile.dev", "perl", "-e1");
    like $app->stderr, qr/cpanfile\.dev has changed since the last `caravan install --cpanfile cpanfile\.dev`/;
    $app->run("exec", "perl", "-e1");
    is $app->stderr, "", "the default's exec doesn't warn about the other file";
};

subtest 'never another file\'s environment' => sub {
    my $app = project();
    $app->run_ok("install");
    $app->run("exec", "--cpanfile", "cpanfile.dev", "perl", "-e", $probe);
    isnt $app->exit_code, 0, "the other file isn't installed: exec fails";
    like $app->stderr, qr/cpanfile\.dev in this project isn't installed yet .*run `caravan install --cpanfile cpanfile\.dev` first/;
    is $app->stdout, "", "... rather than run with the default's modules";

    $app->run("exec", "--cpanfile", "nope", "perl", "-e1");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/--cpanfile nope: there's no /, "a missing file is an error";

    $app->run("run", "--cpanfile", "cpanfile.dev", "-e", $probe);
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^caravan run: the project isn't installed yet; installing the project first, writing cpanfile\.dev\.snapshot/m;
    is $app->stdout, "Class::Tiny\n", "run --cpanfile installs that file first";
    $app->run("run", "-e", $probe);
    is $app->stdout, "Try::Tiny\n";
    unlike $app->stderr, $notice, "and the default stays installed";
};

subtest 'from a subdirectory' => sub {
    my $app = project();
    $app->dir->child('sub')->mkpath;
    $app->run_in_dir('sub', "install");
    is $app->exit_code, 0 or diag $app->stderr;
    $app->run_in_dir('sub', "install", "--cpanfile", "../cpanfile.dev");
    is $app->exit_code, 0 or diag $app->stderr;
    ok $app->dir->child('.caravan/projects/cpanfile.dev/env.json')->exists, "the state is at the project's root";
    ok !$app->dir->child('sub/.caravan')->exists, "... not in the subdirectory";
    my $default_env = $app->dir->child('.caravan/env.json')->slurp;
    for my $round (1, 2) {
        $app->run_in_dir('sub', "exec", "--cpanfile", "../cpanfile.dev", "perl", "-e", $probe);
        is $app->stdout, "Class::Tiny\n", "round $round: exec --cpanfile ../FILE";
        $app->run_in_dir('sub', "exec", "perl", "-e", $probe);
        is $app->stdout, "Try::Tiny\n", "round $round: exec from the subdirectory";
        {
            local $ENV{PERL_CARMEL_CPANFILE} = "../cpanfile.dev";
            $app->run_in_dir('sub', "carmel", "exec", "perl", "-e", $probe);
            is $app->stdout, "Class::Tiny\n", "a relative PERL_CARMEL_CPANFILE is from where caravan runs";
            is $app->stderr, "";
        }
        $app->run_in_dir('sub', "run", "-e", $probe);
        unlike $app->stderr, $notice, "round $round: no reinstall";
    }
    is $app->dir->child('.caravan/env.json')->slurp, $default_env, "the default's state is as it was";
};

subtest 'concurrently' => sub {
    my $app = project();
    $app->write_file("go.sh", <<"SH");
for i in 1 2 3; do
  ( '$caravan' run -e '$probe' > out.d\$i 2> err.d\$i; echo \$? > code.d\$i ) &
  ( '$caravan' run --cpanfile cpanfile.dev -e '$probe' > out.v\$i 2> err.v\$i; echo \$? > code.v\$i ) &
done
wait
SH
    $app->cmd_ok("sh", "go.sh");
    my %notices;
    for my $which ([d => "Try::Tiny\n"], [v => "Class::Tiny\n"]) {
        my($k, $want) = @$which;
        for my $i (1..3) {
            is $app->dir->child("code.$k$i")->slurp, "0\n", "run $k$i succeeded" or diag $app->dir->child("err.$k$i")->slurp;
            is $app->dir->child("out.$k$i")->slurp, $want, "... with its own file's modules";
            $notices{$k}++ if $app->dir->child("err.$k$i")->slurp =~ $notice;
        }
    }
    is $notices{d}, 1, "one install of the default";
    is $notices{v}, 1, "one install of the other";
};

subtest 'a rollout clash is refused' => sub {
    my $app = project();
    $app->run_ok("install");
    $app->run_ok("install", "--cpanfile", "cpanfile.dev");
    $app->run("install", "--frozen", "--local");
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->dir->child('local/.caravan-cpanfile')->slurp, "cpanfile\n", "the rollout records its cpanfile";

    $app->run("install", "--frozen", "--local", "--cpanfile", "cpanfile.dev");
    isnt $app->exit_code, 0, "another cpanfile's rollout into local/ fails";
    like $app->stderr, qr/local holds the modules copied from cpanfile; not replacing them with cpanfile\.dev's\. A project has one local\//;
    ok $app->dir->child('local/lib/perl5/Try/Tiny.pm')->exists, "local/ is as it was";
    ok !$app->dir->child('local/lib/perl5/Class/Tiny.pm')->exists;

    # an install of the other file leaves local/ alone, and its exec doesn't use it
    $app->run("install", "--cpanfile", "cpanfile.dev");
    is $app->exit_code, 0 or diag $app->stderr;
    ok !$app->dir->child('local/lib/perl5/Class/Tiny.pm')->exists, "install --cpanfile doesn't sync another's local/";

    # no directory of its own for the other file (PER-207)
    $app->run("install", "--frozen", "--cpanfile", "cpanfile.dev", "-L", "extlib");
    is $app->exit_code, 2, "install --cpanfile FILE -L DIR is refused";
    ok !$app->dir->child('extlib')->exists;

    $app->run("install", "--frozen", "--local");
    is $app->exit_code, 0, "the default's own rollout still updates" or diag $app->stderr;

    # local/ goes to the other file once it's removed
    $app->dir->child('local')->remove_tree({ safe => 0 });
    $app->run("install", "--frozen", "--local", "--cpanfile", "cpanfile.dev");
    is $app->exit_code, 0, "with local/ gone, the other cpanfile's --local takes it" or diag $app->stderr;
    is $app->dir->child('local/.caravan-cpanfile')->slurp, "cpanfile.dev\n";
    ok $app->dir->child('local/lib/perl5/Class/Tiny.pm')->exists;
};

# a project with only another cpanfile (from Carton's xt/cli/cpanfile.t): --cpanfile or an
# absolute PERL_CARMEL_CPANFILE with caravan carmel names it, it gets
# FILE.snapshot and no cpanfile.snapshot, and list, exec and install --frozen use it
subtest 'only another cpanfile' => sub {
    for my $how ("--cpanfile", "env") {
        my $app = cli();
        $app->cmd_ok("git", "init", "-q", ".");
        $app->write_file('cpanfile.foo', "requires 'Try::Tiny', '== 0.11';\n");
        my $abs = $app->dir->child('cpanfile.foo')->absolute->stringify;
        local $ENV{PERL_CARMEL_CPANFILE} = $how eq "env" ? $abs : undef;
        my @cmd = $how eq "env" ? ("carmel", "install") : ("install", "--cpanfile", "cpanfile.foo");
        $app->run_ok(@cmd);
        ok !$app->dir->child('cpanfile.snapshot')->exists, "$how: no cpanfile.snapshot";
        ok $app->dir->child('cpanfile.foo.snapshot')->exists, "$how: cpanfile.foo.snapshot";
        like $app->dir->child('cpanfile.foo.snapshot')->slurp, qr/^  Try-Tiny-0\.11$/m, "$how: ... pinning Try-Tiny-0.11";
        $app->run_ok(@cmd, "--frozen");
        $app->run_ok("list", "--cpanfile", $abs);
        like $app->stdout, qr/^Try::Tiny \(0\.11\)$/m, "$how: list --cpanfile";
        local $ENV{PERL_CARMEL_CPANFILE} = $abs;
        $app->run_ok("carmel", "exec", "perl", "-MTry::Tiny", "-e", 'print $Try::Tiny::VERSION');
        is $app->stdout, "0.11", "$how: exec loads Try::Tiny 0.11";
    }
};

done_testing;
