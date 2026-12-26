use strict;
use Test::More;
use Bead::Test::Cpanm;

# The cpanfile's `requires 'perl'` is merged into each dependency's requirements, and
# cpanm says "Needs perl" for them too, but only the project fails: Text::Glob's own
# perl requirement is met, so it installs
{
    run_L "--installdeps", "./testdist/cpanfile_perl_too_new";
    like last_build_log, qr/installed Text-Glob-/;
    unlike last_build_log, qr/Bailing out the installation for Text-Glob/;
    like last_build_log, qr/Your Perl \(.*\) is not in the range '5\.099'/;
    ok -e "$ENV{PERL_CPANM_HOME}/perl5/lib/perl5/Text/Glob.pm", "Text::Glob is in the lib";
}

done_testing;
