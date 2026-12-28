# caravan: an install that fails leaves cpanfile.snapshot, cpanfile.snapshot.sha256 and
# .caravan/env.json as the last good install wrote them, byte for byte: they're written once
# everything else (the builds, the rollout) is done, and all three are written to temp files
# before any is renamed into place, so a write error changes none of them.
use strict;
use Test::More;
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name, $version, $makefile_pl) = @_;
    (my $module = $name) =~ s/-/::/g;
    my $dir = "$src/$name-$version";
    mkdir $dir; mkdir "$dir/lib"; mkdir "$dir/lib/Caravan";
    (my $path = $module) =~ s{::}{/}g;
    open my $pm, ">", "$dir/lib/$path.pm" or die; print $pm "package $module; our \$VERSION = '$version'; 1;\n"; close $pm;
    open my $mf, ">", "$dir/Makefile.PL" or die;
    print $mf $makefile_pl // "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$version');\n";
    close $mf;
    system("tar", "czf", "$src/$name-$version.tar.gz", "-C", $src, "$name-$version") == 0 or die;
    "$src/$name-$version.tar.gz";
}
my $broken = dist("Caravan-Broken", "0.01", "die 'this dist does not build';\n");

my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Try::Tiny', '== 0.31';\n");
$app->run_ok("install");

my @state = ("cpanfile.snapshot", "cpanfile.snapshot.sha256", ".caravan/env.json");
my %before = map { $_ => scalar $app->dir->child($_)->slurp_raw } grep { $app->dir->child($_)->exists } @state;
is scalar(keys %before), 3, "the good install wrote all three" or diag explain [keys %before];
my $unchanged = sub {
    my $what = shift;
    is_deeply [grep { $app->dir->child($_)->slurp_raw ne $before{$_} } @state], [], "$what: snapshot, .sha256 and env.json unchanged";
    my @tmp = grep { /\.tmp/ } map { $_->basename } $app->dir->children, $app->dir->child('.caravan')->children;
    is_deeply \@tmp, [], "$what: no temp file left";
};
my $more = "requires 'Try::Tiny', '== 0.31';\nrequires 'Class::Tiny', '== 1.008';\n";

# a requirement that doesn't build
$app->write_cpanfile("requires 'Try::Tiny', '== 0.31';\nrequires 'Caravan::Broken', url => 'file://$broken';\n");
$app->run("install");
isnt $app->exit_code, 0, "an install with a dist that doesn't build fails";
$unchanged->("a build failed");

# the new state can't be written (the project directory is read-only): the .sha256 used to
# be rewritten in place before the snapshot's temp file failed
$app->write_cpanfile($more);
chmod 0555, $app->dir->stringify or die;
$app->run("install");
my ($code, $err) = ($app->exit_code, $app->stderr);
chmod 0755, $app->dir->stringify;
isnt $code, 0, "an install that can't write the snapshot fails";
like $err, qr/cpanfile\.snapshot/, "and says which file" or diag $err;
$unchanged->("the snapshot can't be written");

# the builds are done, and the rollout fails: its ExtUtils::Install puts nothing in place
my $hook = $app->dir->child('hook');
$hook->mkpath;
$hook->child('InstallNothing.pm')->spew(<<'PERL');
package InstallNothing;
use strict;
use Cwd ();
use ExtUtils::Install ();
no warnings 'redefine';
my $install = \&ExtUtils::Install::install;
*ExtUtils::Install::install = sub {
    return 1 if Cwd::getcwd() =~ m{/builds/.+/Class-Tiny-1\.008\z};
    goto &$install;
};
1;
PERL
$app->cmd("env", "PERL5OPT=-I$hook -MInstallNothing", $caravan, "install", "--local");
isnt $app->exit_code, 0, "an install whose rollout fails fails";
like $app->stderr, qr/Class-Tiny-1\.008/, "at the rollout" or diag $app->stderr;
$unchanged->("the rollout failed");

# and once it can, the install writes all three
$app->run_ok("install");
like $app->dir->child('cpanfile.snapshot')->slurp, qr/Class-Tiny-1\.008/, "the snapshot has the new dist";
like $app->dir->child('cpanfile.snapshot.sha256')->slurp, qr/Class-Tiny-1\.008\.tar\.gz/, "the .sha256 too";

done_testing;
