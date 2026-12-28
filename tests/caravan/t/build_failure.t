# caravan: after a failed install, a dist whose own build failed is reported with its build log,
# and one that stopped because what it needs failed says so, after the cause. A configure or
# build failure doesn't suggest --force, which can't help; failed tests (caravan lib install -t)
# say so, with -f.
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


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
my $broken = dist("Caravan-Broken", "0.01", "die 'this dist does not build';\n");
my $needs  = dist("Caravan-NeedsBroken", "0.01", undef, ["Caravan::Broken"]);

my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Caravan::Broken', url => 'file://$broken';\nrequires 'Caravan::NeedsBroken', url => 'file://$needs';\n");
$app->run("install");
isnt $app->exit_code, 0;
my $err = $app->stderr;
like $err, qr/^error: Caravan::Broken \(from \S+Caravan-Broken-0\.01\.tar\.gz\) failed to build\n  build log: /m, "its own build failed: the log";
like $err, qr/^error: Caravan-NeedsBroken-0\.01 \(for Caravan::NeedsBroken\) wasn't built: what it needs failed \(Caravan::Broken\)$/m, "the dist waiting on it";
ok index($err, "error: Caravan::Broken (from") < index($err, "error: Caravan-NeedsBroken-0.01 (for"), "the cause first";
unlike $err, qr/isn't on CPAN/, "a cpanfile url isn't looked up on CPAN";

# the failed step's log tail (stderr isn't a terminal here): under its own name, once
my @tails = $err =~ /^(.+) failed\. The end of its build log:$/mg;
is_deeply \@tails, ["Configuring Caravan-Broken-0.01"], "the configure step's tail, once" or diag $err;
unlike $err, qr/^--->/m, "no cpanm-style ---> line in the main CLI";
like $err, qr/^  \| this dist does not build/m;
unlike $err, qr/--force|-f\b/, "a configure failure suggests no --force";

# make fails: no --force either
my $nomake = dist("Caravan-NoMake", "0.01", "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Caravan::NoMake', VERSION => '0.01');\nsub MY::postamble { qq{pure_all ::\n\tfalse\n} }\n");
$app = cli(clean => 1);
$app->write_cpanfile("requires 'Caravan::NoMake', url => 'file://$nomake';\n");
$app->run("install");
isnt $app->exit_code, 0;
like $app->stderr, qr/^! Installing Caravan::NoMake failed\. See \S+ for details\.$/m, "a build failure: no --force" or diag $app->stderr;
like $app->stderr, qr/^error: Caravan::NoMake \(from \S+\) failed to build$/m;
unlike $app->stderr, qr/--force|Retry with/;

# a project install runs no tests: a dist whose tests fail installs
my $tfail = dist("Caravan-TestFails", "0.01");
{
    my $t = "$src/Caravan-TestFails-0.01/t";
    mkdir $t;
    open my $fh, ">", "$t/fail.t" or die; print $fh "use Test::More tests => 1; ok 0;\n"; close $fh;
    system("tar", "czf", "$src/Caravan-TestFails-0.01.tar.gz", "-C", $src, "Caravan-TestFails-0.01") == 0 or die;
}
$app = cli(clean => 1);
$app->write_cpanfile("requires 'Caravan::TestFails', url => 'file://$tfail';\n");
$app->run("install");
is $app->exit_code, 0, "caravan install doesn't run its tests" or diag $app->stderr;

# failed tests (caravan lib install -t): said as such, with -f, which it takes
$app = cli(clean => 1);
$app->run("lib", "install", "-L", "lib", "-t", $tfail);
isnt $app->exit_code, 0;
like $app->stderr, qr/'s tests failed\. See \S+ for details\. Retry with -f to install it anyway\.$/m, "failed tests: -f" or diag $app->stderr;
unlike $app->stderr, qr/failed to build|--force/;
$app->run("lib", "install", "-L", "lib", "-t", "-f", $tfail);
is $app->exit_code, 0, "-f installs it" or diag $app->stderr;

done_testing;
