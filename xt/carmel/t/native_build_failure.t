# bead: after a failed install, a dist whose own build failed is reported with its build log,
# and one that stopped because what it needs failed says so, after the cause.
use strict;
use Test::More;
use File::Temp ();
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();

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
my @tails = $err =~ /^---> (.+) failed\. The end of its build log:$/mg;
is_deeply \@tails, ["Configuring Bead-Broken-0.01"], "the configure step's tail, once" or diag $err;
like $err, qr/^  \| this dist does not build/m;

done_testing;
