# bead: after a failed install, a dist whose own build failed is reported with its build log,
# and one that stopped because what it needs failed says so, after the cause. A configure or
# build failure doesn't suggest --force, which can't help; failed tests say so, with -f where
# the command takes it.
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name, $version, $makefile_pl, $requires) = @_;
    (my $module = $name) =~ s/-/::/g;
    my $dir = "$src/$name-$version";
    mkdir $dir; mkdir "$dir/lib";
    (my $path = $module) =~ s{::}{/}g;
    my @parts = split m{/}, $path; pop @parts;
    my $d = "$dir/lib"; for (@parts) { $d .= "/$_"; mkdir $d }
    open my $pm, ">", "$dir/lib/$path.pm" or die; print $pm "package $module; our \$VERSION = '$version'; 1;\n"; close $pm;
    my $req = join ", ", map { "'$_' => 0" } @$requires;
    open my $mf, ">", "$dir/Makefile.PL" or die;
    print $mf $makefile_pl // "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$version', PREREQ_PM => { $req });\n";
    close $mf;
    system("tar", "czf", "$src/$name-$version.tar.gz", "-C", $src, "$name-$version") == 0 or die;
    "$src/$name-$version.tar.gz";
}
my $broken = dist("Bead-Broken", "0.01", "die 'this dist does not build';\n");
my $needs  = dist("Bead-NeedsBroken", "0.01", undef, ["Bead::Broken"]);

my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Bead::Broken', url => 'file://$broken';\nrequires 'Bead::NeedsBroken', url => 'file://$needs';\n");
$app->cmd($bead, "install");
isnt $app->exit_code, 0;
my $err = $app->stderr;
like $err, qr/^error: Bead::Broken \(from \S+Bead-Broken-0\.01\.tar\.gz\) failed to build\n  build log: /m, "its own build failed: the log";
like $err, qr/^error: Bead-NeedsBroken-0\.01 \(for Bead::NeedsBroken\) wasn't built: what it needs failed \(Bead::Broken\)$/m, "the dist waiting on it";
ok index($err, "error: Bead::Broken (from") < index($err, "error: Bead-NeedsBroken-0.01 (for"), "the cause first";
unlike $err, qr/isn't on CPAN/, "a cpanfile url isn't looked up on CPAN";

# the failed step's log tail (stderr isn't a terminal here): under its own name, once
my @tails = $err =~ /^(.+) failed\. The end of its build log:$/mg;
is_deeply \@tails, ["Configuring Bead-Broken-0.01"], "the configure step's tail, once" or diag $err;
unlike $err, qr/^--->/m, "no cpanm-style ---> line in the main CLI";
like $err, qr/^  \| this dist does not build/m;
unlike $err, qr/--force|-f\b/, "a configure failure suggests no --force";

# make fails: no --force either
my $nomake = dist("Bead-NoMake", "0.01", "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Bead::NoMake', VERSION => '0.01');\nsub MY::postamble { qq{pure_all ::\n\tfalse\n} }\n");
$app = cli(clean => 1);
$app->write_cpanfile("requires 'Bead::NoMake', url => 'file://$nomake';\n");
$app->cmd($bead, "install");
isnt $app->exit_code, 0;
like $app->stderr, qr/^! Installing Bead::NoMake failed\. See \S+ for details\.$/m, "a build failure: no --force" or diag $app->stderr;
like $app->stderr, qr/^error: Bead::NoMake \(from \S+\) failed to build$/m;
unlike $app->stderr, qr/--force|Retry with/;

# failed tests (-t): said as such, with -f, which bead install takes
my $tfail = dist("Bead-TestFails", "0.01");
{
    my $t = "$src/Bead-TestFails-0.01/t";
    mkdir $t;
    open my $fh, ">", "$t/fail.t" or die; print $fh "use Test::More tests => 1; ok 0;\n"; close $fh;
    system("tar", "czf", "$src/Bead-TestFails-0.01.tar.gz", "-C", $src, "Bead-TestFails-0.01") == 0 or die;
}
$app = cli(clean => 1);
$app->write_cpanfile("requires 'Bead::TestFails', url => 'file://$tfail';\n");
$app->cmd($bead, "install", "-t");
isnt $app->exit_code, 0;
like $app->stderr, qr/^! Bead::TestFails's tests failed\. See \S+ for details\. Retry with -f to install it anyway\.$/m, "failed tests: -f" or diag $app->stderr;
like $app->stderr, qr/^error: Bead::TestFails \(from \S+\) didn't install: its tests failed \(-f installs it anyway\)$/m, "... not 'failed to build'";
unlike $app->stderr, qr/failed to build|--force/;

# bead add has no -f (tests on from bead.toml): its tests failed, and no option it doesn't take
$app = cli(clean => 1);
$app->write_cpanfile("");
$app->write_file("bead.toml", "[install]\ntest = true\n");
$app->cmd($bead, "add", "Bead::TestFails=$tfail");
isnt $app->exit_code, 0;
like $app->stderr, qr/^! Bead::TestFails's tests failed\. See \S+ for details\.$/m, "bead add: no -f" or diag $app->stderr;
unlike $app->stderr, qr/-f\b|--force/;

$app = cli(clean => 1);
$app->write_cpanfile("requires 'Bead::TestFails', url => 'file://$tfail';\n");
$app->cmd($bead, "install", "-t", "-f");
is $app->exit_code, 0, "-f installs it" or diag $app->stderr;

done_testing;
