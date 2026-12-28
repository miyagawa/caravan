use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use File::Spec;
use Test::More;

use Caravan::Test::Cpm;

# caravan cpm install --test is caravan lib install -t: a dependency whose tests fail fails the
# dist that needs it, and neither is installed; another target installs
with_same_local {
    cpm_install 'Module::Build';
    my $r = cpm_install '--test', 'CPAN::Test::Dummy::Perl5::Build::DepeFails';
    isnt $r->exit, 0;
    ok !-f File::Spec->catfile($r->local, qw(lib perl5 CPAN Test Dummy Perl5 Build DepeFails.pm)), "the dist isn't installed";
    ok !-f File::Spec->catfile($r->local, qw(lib perl5 CPAN Test Dummy Perl5 Build Fails.pm)), "nor its dependency whose tests fail";
    like $r->err, qr/CPAN-Test-Dummy-Perl5-Build-Fails-\d/, "which the output names";
};

with_same_local {
    cpm_install 'Module::Build';
    my $r = cpm_install '--test', 'Data::Section::Simple', 'CPAN::Test::Dummy::Perl5::Build::DepeFails';
    isnt $r->exit, 0;
    ok -f File::Spec->catfile($r->local, qw(lib perl5 Data Section Simple.pm)), "the other target is installed";
    ok !-f File::Spec->catfile($r->local, qw(lib perl5 CPAN Test Dummy Perl5 Build DepeFails.pm));
};

# cpm's --final-install isn't kept
{
    my $r = cpm_install '--test', '--final-install=all', 'Data::Section::Simple';
    is $r->exit >> 8, 2;
    like $r->err, qr/^caravan cpm: --final-install isn't supported; caravan has no equivalent\.$/m;
}

done_testing;
