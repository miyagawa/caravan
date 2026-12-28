# bead: the configure/build/test timeouts count time without output, not total time (PER-69).
# Builds run side by side, so a Makefile.PL that keeps making progress (IO-Tty compiles a
# few hundred probes) can take longer than cpanm's 60s on a busy machine; one that goes
# silent is still stopped. BEAD_CONFIGURE_TIMEOUT sets it for every command, and a
# project's bead.toml `install.configure-timeout` for the main CLI (Carton #139, PR #299);
# a front end's --configure-timeout wins over both.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;


my $app = cli(clean => 1);
for my $d (["Slow-Steady", 'for (1..12) { print "probe $_\n"; select undef, undef, undef, 0.25 }'], ["Slow-Silent", 'sleep 3'], ["Slow-Hush", 'sleep 3'], ["Slow-Quiet", 'sleep 3']) {
    my ($name, $code) = @$d;
    (my $mod = $name) =~ s/-/::/;
    (my $path = $name) =~ s{-}{/};
    $app->dir->child("$name-0.01/lib/" . ($path =~ s{/[^/]+$}{}r))->mkpath;
    $app->write_file("$name-0.01/lib/$path.pm", "package $mod;\nour \$VERSION = '0.01';\n1;\n");
    $app->write_file("$name-0.01/Makefile.PL", "use ExtUtils::MakeMaker;\n\$| = 1;\n$code;\nWriteMakefile(NAME => '$mod', VERSION => '0.01');\n");
}

$app->run("cpanm", "--configure-timeout", 2, "-L", "lib", "./Slow-Steady-0.01");
is $app->exit_code, 0, "a configure printing every quarter second runs past a 2s timeout" or diag $app->stderr;

$app->run("cpanm", "--configure-timeout", 2, "-L", "lib", "./Slow-Silent-0.01");
isnt $app->exit_code, 0, "a silent configure is stopped";
like $app->stderr . $app->stdout, qr/Configure failed for .*Slow-Silent/;

{
    local $ENV{BEAD_CONFIGURE_TIMEOUT} = 2;
    $app->run("cpanm", "-L", "lib", "./Slow-Silent-0.01");
    like $app->stderr . $app->stdout, qr/Timed out \(no output for 2s\)/, "BEAD_CONFIGURE_TIMEOUT sets the front end's";
    $app->run("cpanm", "--configure-timeout", 10, "-L", "lib", "./Slow-Silent-0.01");
    is $app->exit_code, 0, "--configure-timeout wins over it" or diag $app->stderr;
    local $ENV{BEAD_CONFIGURE_TIMEOUT} = "2m";
    $app->run("cpanm", "-L", "lib", "./Slow-Silent-0.01");
    isnt $app->exit_code, 0, "a bad BEAD_CONFIGURE_TIMEOUT is an error";
    like $app->stderr, qr/BEAD_CONFIGURE_TIMEOUT must be a number of seconds/;
}

# the main CLI: bead.toml, under the environment, traced (a dist not built above)
system("tar", "-C", $app->dir, "-czf", $app->dir->child("Slow-Hush-0.01.tar.gz"), "Slow-Hush-0.01") == 0 or die;
$app->write_cpanfile("requires 'Slow::Hush', url => 'file:Slow-Hush-0.01.tar.gz';\n");
$app->write_file('bead.toml', "[install]\nconfigure-timeout = 2\n");
{
    local $ENV{BEAD_TRACE} = 1;
    $app->run("install");
}
isnt $app->exit_code, 0, "bead.toml's configure-timeout stops a silent configure" or diag $app->stderr;
like $app->stderr, qr/^\[trace [^\]]*\] setting install.configure-timeout = 2 \(\S+bead\.toml:2\)$/m, "traced from bead.toml's line";
like $app->stderr . $app->stdout, qr/no output for 2s/ or diag $app->stderr . $app->stdout;
{
    local $ENV{BEAD_CONFIGURE_TIMEOUT} = 10;
    $app->run("install");
    is $app->exit_code, 0, "BEAD_CONFIGURE_TIMEOUT wins over bead.toml" or diag $app->stderr;
}
$app->write_file('bead.toml', "[install]\nconfigure-timeout = \"2m\"\n");
$app->run("install");
like $app->stderr, qr/bead\.toml:2: install\.configure-timeout must be a number of seconds/, "a bad value is an error naming the line";

# bead lib install, under BEAD_CONFIGURE_TIMEOUT: the silent configure fails the run, named,
# with where its log is, and the other target is still installed (from cpm's 28_timeout.t)
{
    local $ENV{BEAD_CONFIGURE_TIMEOUT} = 2;
    $app->run("lib", "install", "-L", "lib-timeout", "./Slow-Quiet-0.01", "File::pushd");
}
isnt $app->exit_code, 0, "lib install: a silent configure fails the run";
like $app->stderr, qr/^! Timed out \(no output for 2s\)/m or diag $app->stderr;
like $app->stderr, qr{^! Configure failed for \./Slow-Quiet-0\.01\. See \S+ for details\.$}m, "naming the dist and its build log" or diag $app->stderr;
ok installed_version($app->dir->child("lib-timeout"), "File-pushd"), "the other target is installed";
ok !module_file($app->dir->child("lib-timeout"), "Slow::Quiet"), "the one that timed out isn't";

done_testing;
