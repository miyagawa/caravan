# caravan: the configure timeout in caravan.toml and under CARAVAN_CONFIGURE_TIMEOUT for the main
# CLI and caravan lib install: the second half of configure_timeout.t, as a file of its own so
# prove -j runs the halves side by side (each waits out a few timeouts). The dists are
# made as there.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(clean => 1);
for my $d (["Slow-Steady", 'for (1..12) { print "probe $_\n"; select undef, undef, undef, 0.25 }'], ["Slow-Silent", 'sleep 3'], ["Slow-Hush", 'sleep 3'], ["Slow-Quiet", 'sleep 3']) {
    my ($name, $code) = @$d;
    (my $mod = $name) =~ s/-/::/;
    (my $path = $name) =~ s{-}{/};
    $app->dir->child("$name-0.01/lib/" . ($path =~ s{/[^/]+$}{}r))->mkpath;
    $app->write_file("$name-0.01/lib/$path.pm", "package $mod;\nour \$VERSION = '0.01';\n1;\n");
    $app->write_file("$name-0.01/Makefile.PL", "use ExtUtils::MakeMaker;\n\$| = 1;\n$code;\nWriteMakefile(NAME => '$mod', VERSION => '0.01');\n");
}

# the main CLI: caravan.toml, under the environment, traced (a dist not built above)
system("tar", "-C", $app->dir, "-czf", $app->dir->child("Slow-Hush-0.01.tar.gz"), "Slow-Hush-0.01") == 0 or die;
$app->write_cpanfile("requires 'Slow::Hush', url => 'file:Slow-Hush-0.01.tar.gz';\n");
$app->write_file('caravan.toml', "[install]\nconfigure-timeout = 2\n");
{
    local $ENV{CARAVAN_TRACE} = 1;
    $app->run("install");
}
isnt $app->exit_code, 0, "caravan.toml's configure-timeout stops a silent configure" or diag $app->stderr;
like $app->stderr, qr/^\[trace [^\]]*\] setting install.configure-timeout = 2 \(\S+caravan\.toml:2\)$/m, "traced from caravan.toml's line";
like $app->stderr . $app->stdout, qr/no output for 2s/ or diag $app->stderr . $app->stdout;
{
    local $ENV{CARAVAN_CONFIGURE_TIMEOUT} = 10;
    $app->run("install");
    is $app->exit_code, 0, "CARAVAN_CONFIGURE_TIMEOUT wins over caravan.toml" or diag $app->stderr;
}
$app->write_file('caravan.toml', "[install]\nconfigure-timeout = \"2m\"\n");
$app->run("install");
like $app->stderr, qr/caravan\.toml:2: install\.configure-timeout must be a number of seconds/, "a bad value is an error naming the line";

# caravan lib install, under CARAVAN_CONFIGURE_TIMEOUT: the silent configure fails the run, named,
# with where its log is, and the other target is still installed (from cpm's 28_timeout.t)
{
    local $ENV{CARAVAN_CONFIGURE_TIMEOUT} = 2;
    $app->run("lib", "install", "-L", "lib-timeout", "./Slow-Quiet-0.01", "File::pushd");
}
isnt $app->exit_code, 0, "lib install: a silent configure fails the run";
like $app->stderr, qr/^! Timed out \(no output for 2s\)/m or diag $app->stderr;
like $app->stderr, qr{^! Configure failed for \./Slow-Quiet-0\.01\. See \S+ for details\.$}m, "naming the dist and its build log" or diag $app->stderr;
ok installed_version($app->dir->child("lib-timeout"), "File-pushd"), "the other target is installed";
ok !module_file($app->dir->child("lib-timeout"), "Slow::Quiet"), "the one that timed out isn't";

done_testing;
