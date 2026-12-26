# bead: `bead carmel rollout` copies the runtime, test and develop requirements, as Carmel's
# rollout does; `bead install --local` copies the runtime ones only, unless --with-test or
# --with-develop (PER-174)
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = "$src/$name-0.01";
    system("mkdir", "-p", "$dir/lib/" . ($path =~ s{/[^/]+$}{}r)) == 0 or die;
    open my $pm, ">", "$dir/lib/$path.pm" or die; print $pm "package $module; our \$VERSION = '0.01'; 1;\n"; close $pm;
    open my $mf, ">", "$dir/Makefile.PL" or die;
    print $mf "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '0.01');\n";
    close $mf;
    system("tar", "czf", "$src/$name-0.01.tar.gz", "-C", $src, "$name-0.01") == 0 or die;
    "$src/$name-0.01.tar.gz";
}
my %d = map { $_ => dist("Bead-Ro$_") } qw(Run Test Dev);

my $app = cli(clean => 1);
$app->write_cpanfile(<<"CF");
requires 'Bead::RoRun', url => 'file://$d{Run}';
on test => sub { requires 'Bead::RoTest', url => 'file://$d{Test}' };
on develop => sub { requires 'Bead::RoDev', url => 'file://$d{Dev}' };
CF
$app->cmd_ok($bead, "carmel", "install");
$app->cmd_ok($bead, "carmel", "rollout");
my $lib = $app->dir->child("local/lib/perl5/Bead");
ok -e $lib->child("Ro$_.pm"), "carmel rollout copies Bead::Ro$_" for qw(Run Test Dev);

# carmel rollout takes no directory (PER-207)
for my $opt (qw(--path -p -L)) {
    $app->cmd($bead, "carmel", "rollout", $opt, "elsewhere");
    isnt $app->exit_code, 0, "carmel rollout $opt DIR is refused";
    like $app->stderr, qr/Usage: carmel rollout\n/;
}
ok !$app->dir->child('elsewhere')->exists;

my $dir = $app->dir->child('local');
$dir->remove_tree({ safe => 0 });
$app->cmd_ok($bead, "install", "--local");
ok -e "$dir/lib/perl5/Bead/RoRun.pm", "install --local copies the runtime requirement";
ok !-e "$dir/lib/perl5/Bead/Ro$_.pm", "but not Bead::Ro$_" for qw(Test Dev);

done_testing;
