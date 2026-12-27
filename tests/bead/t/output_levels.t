# bead: what bead's own commands print at each level, piped and on a terminal. The default
# is a summary and the changes on stderr, no line per dist; -q prints errors only; -v adds
# each dist's steps; -vv the build commands' own output. build.log has everything, always.
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name, $version, $makefile_pl) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = "$src/$name-$version";
    mkdir $dir; mkdir "$dir/lib"; mkdir "$dir/lib/Bead";
    open my $pm, ">", "$dir/lib/$path.pm" or die; print $pm "package $module; our \$VERSION = '$version'; 1;\n"; close $pm;
    open my $mf, ">", "$dir/Makefile.PL" or die;
    print $mf $makefile_pl // "print qq{bead-raw-output-marker\\n}; use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$version');\n";
    close $mf;
    system("tar", "czf", "$src/$name-$version.tar.gz", "-C", $src, "$name-$version") == 0 or die;
    "$src/$name-$version.tar.gz";
}
my $good   = dist("Bead-OutLv", "0.01");
my $other  = dist("Bead-OutOther", "0.01");
my $broken = dist("Bead-OutBroken", "0.01", "die 'this dist does not build';\n");

# a project with the one dist, and a BEAD_HOME of its own: each install builds it
sub project {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::OutLv', url => 'file://$good';\n");
    $app;
}
sub build_log { my $app = shift; scalar $app->dir->child(".state/bead-home/build.log")->slurp }

subtest 'default, piped: the summary and the changes on stderr' => sub {
    my $app = project();
    $app->cmd_ok($bead, "install");
    is $app->stdout, "", "nothing on stdout";
    like $app->stderr, qr/\AInstalled 1 dist in \S+ \(built 1\)\n \+ Bead-OutLv 0\.01\n\z/, "one summary, one change" or diag $app->stderr;
    unlike $app->stderr, qr/Successfully installed|Built|Configuring|Working on|bead-raw-output-marker/, "no line per dist";
    my $log = build_log($app);
    like $log, qr/^Built Bead-OutLv-0\.01$/m, "build.log: a build into the artifact repository, not an install";
    unlike $log, qr/Successfully installed Bead-OutLv/;
    like $log, qr/bead-raw-output-marker/, "and the command's output";
};

subtest '-q: nothing when it works' => sub {
    my $app = project();
    $app->cmd_ok($bead, "install", "-q");
    is $app->stdout . $app->stderr, "", "silent";
    like build_log($app), qr/bead-raw-output-marker/, "build.log still has it all";
    $app->cmd_ok($bead, "add", "-q", $other);
    is $app->stdout . $app->stderr, "", "add -q";
    $app->cmd_ok($bead, "update", "-q");
    is $app->stdout . $app->stderr, "", "update -q";
    $app->cmd_ok($bead, "remove", "-q", "Bead::OutOther");
    is $app->stdout . $app->stderr, "", "remove -q";
    # before the command too, as cargo takes it
    $app->cmd_ok($bead, "-q", "add", $other);
    is $app->stdout . $app->stderr, "", "bead -q add";
    $app->cmd_ok($bead, "--quiet", "remove", "Bead::OutOther");
    is $app->stdout . $app->stderr, "", "bead --quiet remove";
};

subtest '-v: the steps, without the commands\' output' => sub {
    my $app = project();
    $app->cmd_ok($bead, "install", "-v");
    like $app->stderr, qr/^Configuring Bead-OutLv-0\.01 \.\.\. OK$/m, "the step lines";
    like $app->stderr, qr/^Built Bead-OutLv-0\.01$/m, "a build, said as one";
    unlike $app->stderr, qr/bead-raw-output-marker/, "not the commands' output";
    like $app->stderr, qr/^Installed 1 dist in /m, "and the summary";
    is $app->stdout, "", "on stderr";
};

subtest '-vv: and the commands\' output' => sub {
    my $app = project();
    $app->cmd_ok($bead, "install", "-vv");
    like $app->stdout . $app->stderr, qr/bead-raw-output-marker/, "the output of Makefile.PL";
    like build_log($app), qr/bead-raw-output-marker/, "teed into build.log";
    $app = project();
    $app->cmd_ok($bead, "install", "-v", "-v");
    like $app->stdout . $app->stderr, qr/bead-raw-output-marker/, "-v -v is -vv";
};

subtest 'a failure: the cause, the tail and the log, the hint with -v' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::OutBroken', url => 'file://$broken';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^error: Bead::OutBroken .* failed to build\n  build log: \S+build\.log$/m, "the cause and the run's build.log";
    like $app->stderr, qr/^  \| .*this dist does not build/m, "the log tail";
    unlike $app->stderr, qr/BEAD_DISABLE/, "no troubleshooting hint by default";
    $app->cmd($bead, "install", "-v");
    like $app->stderr, qr/BEAD_DISABLE=all/, "-v gives it";
    $app->cmd($bead, "install", "-q");
    like $app->stderr, qr/^error: Bead::OutBroken/m, "-q: still the error";
};

subtest 'bead lib install: the summary names the place and perl, -v says it first' => sub {
    my $app = cli(clean => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd_ok($bead, "lib", "install", "-l", $lib, $good);
    unlike $app->stderr, qr/Installing into/, "nothing up front";
    like $app->stderr, qr/^Installed 1 dist into \Q$lib\E \(perl 5\.\d+\.\d+\)$/m, "the summary: where, and the perl's version";
    unlike $app->stderr, qr/Successfully|Configuring/;
    $app->cmd_ok($bead, "lib", "install", "-q", "--reinstall", "-l", $lib, $good);
    is $app->stdout . $app->stderr, "", "-q: no header, summary or shell hints";
    $app->cmd_ok($bead, "lib", "install", "-v", "--reinstall", "-l", $lib, $good);
    like $app->stderr, qr/^Installing into \Q$lib\E for perl 5\.\d+\.\d+ \(\S+\)$/m, "-v: the perl's path";
};

my %script = (darwin => sub { ("script", "-q", "/dev/null", @_) }, linux => sub { ("script", "-qec", join(" ", map quotemeta, @_), "/dev/null") });
SKIP: {
    skip "no script(1) for a terminal", 1 unless $script{$^O} && grep { -x "$_/script" } split /:/, $ENV{PATH};
    # script(1) needs a stdin it can read terminal settings from (not a socket)
    skip "script(1) can't make a terminal here", 1 unless system(join(" ", map quotemeta, $script{$^O}->("true")) . " >/dev/null 2>&1") == 0;
    subtest 'on a terminal: the status line is gone at the end' => sub {
        my $app = project();
        $app->cmd_ok("env", "TERM=xterm", $script{$^O}->($bead, "install"));
        (my $out = $app->stdout) =~ s/\r\n/\n/g;
        my @parts = split /\r\e\[2K/, $out;
        like $parts[-1], qr/^Installed 1 dist in \S+ \(built 1\)\n \+ Bead-OutLv 0\.01\n/m, "the summary on a clean line" or diag explain $out;
        # cpanm's per-dist lines, not the status line's "Configuring 0/1 · Foo"
        unlike $out, qr/Successfully installed|^Configuring \S+ \.\.\./m;
        $app = project();
        $app->cmd_ok("env", "TERM=dumb", $script{$^O}->($bead, "install"));
        unlike $app->stdout, qr/\e\[/, "TERM=dumb: no terminal effects";
        like $app->stdout, qr/Installed 1 dist in/;
    };
}

done_testing;
